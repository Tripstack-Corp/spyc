//! `[b` and `gp` to a closed file whose text was let go of: it is read again,
//! and the user may press more before it is there.

use super::*;
use crate::app::pager_history::{Room, with_room};
use crate::fs::read_watch::ReadWatch;

/// Take in what the workers have, until they are done.
fn wait_for(app: &mut App) -> Vec<Effect> {
    let mut patience = crate::patience::Patience::new("the file to be in");
    let mut effects = Vec::new();
    while !app.runtime.project().file_loads.is_empty() {
        patience.tick(|| "the file is never all in".to_owned());
        std::thread::sleep(std::time::Duration::from_millis(2));
        app.drain_file_loads();
        effects.extend(app.take_due_copy());
        app.settle_closed_views();
    }
    draw(app);
    effects
}

/// An app with one file of 20,000 lines let go of at line 15,000. Its type has
/// no colours: [`wait_for`] would wait for them too, which take many times as
/// long as the text and change nothing these tests look at.
fn with_one_let_go(test: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.unknown");
    std::fs::write(&path, numbered(20_000)).unwrap();
    let room = Room {
        all: 0,
        small: 1000,
    };
    crate::state::with_state_root(&tmp.path().join("state"), || {
        with_room(room, || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.handle_resize(100, 30);
            let dest = crate::app::file_ops::PagerDest::Overlay { scroll: None };
            app.open_file_now(&path, None, dest);
            draw(&mut app);
            wait_for(&mut app);
            keys(&mut app, ":15000\nq");
            app.settle_closed_views();
            test(&mut app, &path);
        });
    });
}

/// A file that may not be read, is gone or became something else keeps its row
/// and its place, and says why it has no text.
#[test]
fn a_file_that_cannot_be_read_again_keeps_its_row() {
    use std::os::unix::fs::PermissionsExt as _;
    for what in ["unreadable", "gone", "a folder"] {
        with_one_let_go(|app, path| {
            let aside = path.with_extension("aside");
            let mode = |bits| std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits));
            match what {
                "unreadable" => mode(0o0).unwrap(),
                _ => std::fs::rename(path, &aside).unwrap(),
            }
            if what == "a folder" {
                std::fs::create_dir(path).unwrap();
            }
            app.dispatch_command("bprev");
            draw(app);
            wait_for(app);
            let view = app.view.project().pager.as_ref();
            let view = view.unwrap_or_else(|| panic!("{what}: its row is gone"));
            let said = view.lines[1].to_string();
            assert!(said.starts_with("[its text is gone"), "{what}: {said}");
            assert!(flash(app).contains("can't be read again"), "{what}");
            let no_file = said.contains("it is no longer a file");
            assert_eq!(no_file, what == "a folder", "{said}");
            match what {
                "unreadable" => mode(0o600).unwrap(),
                "a folder" => {
                    std::fs::remove_dir(path).unwrap();
                    std::fs::rename(&aside, path).unwrap();
                }
                _ => std::fs::rename(&aside, path).unwrap(),
            }
            keys(app, "q");
            app.dispatch_command("bprev");
            wait_for(app);
            assert_eq!(place(app), (14_999, 0), "{what}");
            assert_eq!(pager(app).lines.len(), 20_000, "{what}");
        });
    }
}

/// So does one whose worker gets no thread, or panics as it reads: the view
/// never stays one that loads.
#[test]
fn a_file_whose_worker_stops_keeps_its_row() {
    for what in ["no thread", "a panic"] {
        with_one_let_go(|app, path| {
            if what == "no thread" {
                crate::threads::with_no_threads(|| app.dispatch_command("bprev"));
            } else {
                let disk = ReadWatch::holding(path);
                app.dispatch_command("bprev");
                disk.until_held();
                disk.fail();
            }
            wait_for(app);
            let view = pager(app);
            assert!(view.loading.is_none(), "{what}: it still loads");
            let said = view.lines[1].to_string();
            assert!(said.starts_with("[its text is gone"), "{what}: {said}");
            assert!(flash(app).contains("can't be read again"), "{what}");
            keys(app, "q");
            app.dispatch_command("bprev");
            wait_for(app);
            assert_eq!(place(app), (14_999, 0), "{what}");
            assert_eq!(pager(app).lines.len(), 20_000, "{what}");
        });
    }
}

/// The loop doesn't look at the disk to go back to a file: one that doesn't
/// answer leaves every key working, and `Esc` or `q` gives up.
#[test]
fn going_back_to_a_file_waits_for_no_disk() {
    for give_up in ["\u{1b}", "q", "jq", "j[b"] {
        with_one_let_go(|app, path| {
            app.set_pager(PagerView::new_plain("now", vec!["y".into()]));
            draw(app);
            let disk = ReadWatch::holding(path);
            keys(app, "[b");
            assert!(pager(app).loading.is_some(), "it is still being read");
            disk.until_held();
            assert_eq!(disk.reads_on_this_thread(), 0);
            keys(app, "]b");
            assert_eq!(pager(app).title, "now");
            keys(app, "[b");
            assert_eq!(pager(app).title, "a.unknown");
            assert_eq!(disk.reads(), 1, "one worker waits for it, not two");
            keys(app, give_up);
            if give_up == "j[b" {
                assert_eq!(flash(app), "no older buffers");
                return;
            }
            assert!(app.view.project().pager.is_none(), "{give_up:?}");
            disk.let_go();
            app.dispatch_command("bprev");
            wait_for(app);
            assert_eq!(place(app), (14_999, 0), "{give_up:?}");
        });
    }
}

/// Keys pressed before the file is there do what they do once it is.
#[test]
fn keys_at_once_after_going_back_act_from_the_old_place() {
    for typed in ["j", "Gk", "/00015500\n", "?line\nn", "/q\n", "VVjj"] {
        with_one_let_go(|app, _| {
            app.dispatch_command("bprev");
            draw(app);
            keys(app, typed);
            wait_for(app);
            assert_as_at_rest(app, typed);
        });
    }
}

/// That `typed`, pressed early, has left the view where it leaves one at rest.
#[track_caller]
fn assert_as_at_rest(app: &mut App, typed: &str) {
    let state = |app: &App| {
        let view = pager(app);
        let ends = view.visual.map(|v| (v.anchor, v.cursor));
        (place(app), ends, view.current_match_line())
    };
    let early = state(app);
    // What the file at rest gives.
    keys(app, "\u{1b}");
    if app.view.project().pager.is_none() {
        app.dispatch_command("bprev");
        wait_for(app);
    }
    let view = app.view.project_mut().pager.as_mut().unwrap();
    view.cancel_search();
    keys(app, ":15000\n");
    assert_eq!(place(app), (14_999, 0));
    keys(app, typed);
    assert_eq!(early, state(app), "{typed:?}, early and at rest");
}

/// The file a view goes back to, read `part` bytes at a time and handed over a
/// piece at a time in place of what its worker reads.
fn by_the_piece(app: &mut App, path: &Path, part: usize) -> Feed {
    let request = request(path, BIG);
    let mut pieces = VecDeque::from([Piece::Found(look_again(path).unwrap())]);
    let wanted = Arc::new(());
    load(&request, part, &Arc::downgrade(&wanted), &mut |piece| {
        pieces.push_back(piece);
        true
    })
    .unwrap();
    pieces.push_back(Piece::Done);
    let (tx, rx) = std::sync::mpsc::channel();
    app.runtime.project_mut().file_loads[0].pieces = rx;
    Feed {
        tx,
        pieces,
        request,
    }
}

/// They do so too when the loop has the line they act from before it has the
/// rest, and when it has every line but not the word that it is the last.
#[test]
fn keys_at_once_after_going_back_act_alike_however_the_file_comes_in() {
    let pages = " ".repeat(50);
    let mut differ = Vec::new();
    for part in [64 * 1024, NEXT] {
        for typed in [
            "j",
            "Gk",
            "Gkk",
            "VVjj",
            "VVGk",
            ":19000\nk",
            "/00019000\nk",
            "?line\nn",
            &pages,
        ] {
            let ran = std::panic::catch_unwind(|| {
                with_one_let_go(|app, path| {
                    app.dispatch_command("bprev");
                    let mut feed = by_the_piece(app, path, part);
                    draw(app);
                    keys(app, typed);
                    while feed.next(app) {
                        app.take_due_copy();
                    }
                    assert_as_at_rest(app, typed);
                });
            });
            if ran.is_err() {
                differ.push((part, typed));
            }
        }
    }
    assert!(differ.is_empty(), "in parts of, and typed: {differ:?}");
}

/// `j` needs no more than the lines about it, so it waits for no others. `G`
/// waits for the last one, what is pressed after it waits with it, and `Esc`
/// still closes the view.
#[test]
fn a_key_waits_for_the_rest_only_if_it_needs_it() {
    with_one_let_go(|app, path| {
        app.dispatch_command("bprev");
        let mut feed = by_the_piece(app, path, 64 * 1024);
        draw(app);
        keys(app, "jG");
        while place(app) == (0, 0) {
            assert!(feed.next(app), "premise: its line comes");
            app.take_due_copy();
        }
        assert!(pager(app).more_below(), "premise: more is to come");
        keys(app, "k");
        assert_eq!(place(app), (15_000, 0), "`j` alone acted");
        let said = flash(app);
        assert!(said.contains("your keys wait"), "{said:?}");
        keys(app, "\u{1b}");
        assert!(
            app.view.project().pager.is_none(),
            "`Esc` waits for nothing"
        );
    });
}

/// Nor does a page, down or up, or the help: none hangs on the last line.
#[test]
fn a_page_or_the_help_does_not_wait_for_the_rest() {
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let mut wait = Vec::new();
    for pressed in [
        plain(KeyCode::PageDown),
        plain(KeyCode::Char('b')),
        ctrl('d'),
        ctrl('u'),
        plain(KeyCode::Char('H')),
    ] {
        with_one_let_go(|app, path| {
            app.dispatch_command("bprev");
            let mut feed = by_the_piece(app, path, 64 * 1024);
            draw(app);
            app.handle_pager_key(pressed);
            while !pager(app).is_help() && place(app) == (0, 0) {
                assert!(feed.next(app), "premise: its line comes");
                app.take_due_copy();
            }
            if !pager(app).is_help() {
                assert!(pager(app).more_below(), "premise: more is to come");
                if place(app) == (14_999, 0) {
                    wait.push(pressed.code);
                }
            }
        });
    }
    assert!(wait.is_empty(), "{wait:?} wait for the end");
}

/// In a table `j`, a page and `y` need no more than the rows about them.
#[test]
fn a_key_in_a_table_waits_for_no_more_than_its_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.csv");
    let row = |i| format!("{i},name {i}\n");
    let text = "id,name\n".to_owned() + &(1..=60_000).map(row).collect::<String>();
    std::fs::write(&path, text).unwrap();
    let room = Room {
        all: 0,
        small: 1000,
    };
    crate::state::with_state_root(&tmp.path().join("state"), || {
        with_room(room, || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.handle_resize(100, 30);
            let dest = crate::app::file_ops::PagerDest::Overlay { scroll: None };
            app.open_file_now(&path, None, dest);
            draw(&mut app);
            wait_for(&mut app);
            keys(&mut app, ":15000\n");
            let row = |app: &App| pager(app).table.as_ref().map_or(0, |table| table.cell().0);
            let old = row(&app);
            assert!(old > 14_000, "premise: {old}");
            keys(&mut app, "q");
            app.settle_closed_views();
            app.dispatch_command("bprev");
            let mut feed = by_the_piece(&mut app, &path, 64 * 1024);
            draw(&mut app);
            keys(&mut app, "jj y");
            let mut copies = 0;
            while row(&app) < old {
                assert!(feed.next(&mut app), "premise: its row comes");
                copies += app.take_due_copy().len();
            }
            // A screen or two of rows below it, and no more.
            for _ in 0..3 {
                assert!(feed.next(&mut app));
                copies += app.take_due_copy().len();
            }
            assert!(pager(&app).more_below(), "premise: more is to come");
            assert!(row(&app) > old + 2, "they wait at {}", row(&app));
            assert_eq!(copies, 1);
        });
    });
}

/// So is what they select copied, once.
#[test]
fn a_selection_copied_at_once_after_going_back_is_of_the_old_place() {
    with_one_let_go(|app, _| {
        app.dispatch_command("bprev");
        draw(app);
        keys(app, "VVjy");
        let effects = wait_for(app);
        let copy = copied(&effects).expect("a copy");
        let lines = "line 00015000 of a file\nline 00015001 of a file";
        assert!(copy.ends_with(lines), "{copy}");
    });
}

/// It says that the file isn't what it was as it was closed.
#[test]
fn a_file_changed_since_it_was_closed_says_so() {
    with_one_let_go(|app, path| {
        std::fs::write(path, numbered(20_001)).unwrap();
        app.dispatch_command("bprev");
        draw(app);
        wait_for(app);
        let said = flash(app);
        assert!(said.contains("changed since it was closed"), "{said}");
        assert_eq!(pager(app).lines.len(), 20_001);
    });
}

/// `:2000` and then `VVG` before line 2000 is in selects from there.
#[test]
fn a_selection_begun_after_a_line_still_to_come_starts_on_it() {
    let text = numbered(20_000);
    with_feed("a.log", text.as_bytes(), 2000, BIG, |app, feed| {
        feed.next(app);
        keys(app, ":2000\nVVGy");
        let mut copies = Vec::new();
        while feed.next(app) {
            copies.extend(app.take_due_copy());
        }
        let copy = copied(&copies).expect("a copy");
        let (_, copy) = copy.split_once("\n\n").unwrap();
        assert!(copy.starts_with("line 00002000 "), "{}", &copy[..40]);
        assert!(copy.ends_with("line 00020000 of a file"));
    });
    // `Esc` gives the selection up, and the view goes to its line.
    with_feed("a.log", text.as_bytes(), 2000, BIG, |app, feed| {
        feed.next(app);
        keys(app, ":2000\nVVj\u{1b}");
        while feed.next(app) {
            assert!(app.take_due_copy().is_empty());
        }
        assert!(!pager(app).is_visual() && !pager(app).is_placement());
        assert_eq!(place(app), (1999, 0));
    });
}

/// The place a file is left at is kept under the name it was opened by, with no
/// look at the disk as it closes: that may no longer answer. A link that leads
/// elsewhere by then shows which look it is.
#[test]
fn a_file_is_closed_without_a_look_at_the_disk() {
    for (lines, before) in [(20_000, ""), (300, ""), (20_000, "q[b")] {
        let tmp = tempfile::tempdir().unwrap();
        let [a, b, link] =
            ["a", "b", "link"].map(|name| tmp.path().join(format!("{name}.unknown")));
        std::fs::write(&a, numbered(lines)).unwrap();
        std::fs::write(&b, numbered(lines)).unwrap();
        std::os::unix::fs::symlink(&a, &link).unwrap();
        let room = Room {
            all: 0,
            small: 1000,
        };
        crate::state::with_state_root(&tmp.path().join("state"), || {
            with_room(room, || {
                let mut app = App::test_app(tmp.path().to_path_buf());
                app.handle_resize(100, 30);
                let open = |app: &mut App, path: &Path| {
                    let dest = crate::app::file_ops::PagerDest::Overlay { scroll: None };
                    app.open_file_now(path, None, dest);
                    draw(app);
                    wait_for(app);
                };
                open(&mut app, &link);
                keys(&mut app, ":200\n");
                if !before.is_empty() {
                    keys(&mut app, "q");
                    app.settle_closed_views();
                    open(&mut app, &b);
                    keys(&mut app, "[b");
                    wait_for(&mut app);
                }
                std::fs::remove_file(&link).unwrap();
                std::os::unix::fs::symlink(&b, &link).unwrap();
                keys(&mut app, ":250\nq");
                let kept = |path: &Path| app.view.pager_positions.get(path);
                let case = format!("{lines} lines, {before:?}");
                assert_eq!(kept(&a), Some(249), "{case}");
                assert_ne!(kept(&b), Some(249), "{case}");
            });
        });
    }
}

/// Keys pressed before the text is in that open the help, and move in it, do as
/// they do in a view at rest: none is lost.
#[test]
fn a_key_after_the_help_that_waits_acts_in_the_help() {
    let mut ends = Vec::new();
    for early in [false, true] {
        with_one_let_go(|app, _| {
            app.dispatch_command("bprev");
            if !early {
                wait_for(app);
            }
            keys(app, "jHj");
            wait_for(app);
            let view = pager(app);
            ends.push((view.is_help(), view.scroll));
        });
    }
    assert_eq!(ends[0], ends[1], "at rest, then early");
}
