//! Opening a file leaves the loop free, however slow the file is to come
//! (#2837), as one still in iCloud is: every key that shows one, `Esc`, what is
//! typed meanwhile and what lands late.

use super::super::archive::build_zip;
use super::*;
use crate::app::view_state::PagerReturn;
use crate::ui::pager::{Mount, PagerView};

type Open = fn(&mut Loop);

pub(super) fn z(on: &Loop) -> PathBuf {
    on.here.join("z.txt")
}

fn enter(on: &mut Loop) {
    on.on(&z(on));
    on.keys("\n");
}

pub(super) fn split(on: &mut Loop) {
    on.on(&z(on));
    on.ctrl('s');
    on.keys("|");
}

/// Each way to a view of `z.txt` that takes the list's place.
const OPENERS: [(&str, Open); 6] = [
    ("Enter", enter),
    ("D", |on| {
        on.on(&z(on));
        on.keys("D");
    }),
    ("Enter on a link", |on| {
        let link = on.here.join("1link");
        std::os::unix::fs::symlink(z(on), &link).unwrap();
        on.app.state.refresh_listing();
        on.on(&link);
        on.keys("\n");
    }),
    ("Enter in the inventory", |on| {
        let path = z(on);
        let col = on.app.state.cur_mut();
        col.view = View::Inventory;
        col.rows = vec![crate::app::RowData {
            path,
            display: "z.txt".into(),
            kind: crate::fs::EntryKind::File,
            deleted: false,
            away: false,
            entry_id: None,
        }];
        col.cursor.index = 0;
        on.keys("\n");
    }),
    ("gF", |on| {
        let here = on.here.clone();
        on.app
            .goto_file_navigate(vec!["z.txt:1".into()], here, true);
        on.settle();
    }),
    ("back from the editor", |on| {
        on.app.view.project_mut().pending_pager_return = Some(PagerReturn::SourceFile {
            path: z(on),
            scroll: 0,
            mount: Mount::Overlay,
            pane_scroll: false,
        });
        on.app.restore_pending_pager_return();
        on.settle();
    }),
];

/// Go on as the loop does until a read of the file has begun.
fn until_read(on: &mut Loop, slow: &ReadWatch) {
    crate::patience::until("the file's read", Duration::from_millis(1), || {
        on.pass();
        slow.reads() > 0
    });
}

/// Go on until nothing is being opened.
pub(super) fn land_file(on: &mut Loop) {
    crate::patience::until("the file to land", Duration::from_millis(1), || {
        on.pass();
        !on.app.state.a_folder_is_opening()
    });
}

pub(super) fn pager(on: &Loop) -> Option<&PagerView> {
    on.app.view.project().pager.as_ref()
}

fn title(on: &Loop) -> &str {
    pager(on).map_or("", |view| &view.title)
}

/// Fill `path` with `lines` lines, each `line N`.
fn write_lines(path: &Path, lines: usize) {
    let text: Vec<String> = (1..=lines).map(|n| format!("line {n}\n")).collect();
    std::fs::write(path, text.concat()).unwrap();
}

/// No way in reads on the loop: a program's output is drawn as the file is
/// read, and the file opens once it is there.
#[test]
fn no_way_to_a_file_holds_the_loop() {
    for (name, open) in OPENERS {
        with_loop(|on| {
            let (here, go) = (on.here.clone(), on.here.join("go"));
            let says = crate::test_programs::runs_once_written(&go);
            assert!(on.app.open_landed_tab_in(&says, &here), "premise: a tab");
            on.app.set_pane_focus(false);
            on.app.snapshot_pane_routing();
            let slow = ReadWatch::holding(&z(on));
            open(on);
            until_read(on, &slow);
            assert!(pager(on).is_none(), "{name}: an empty view");
            std::fs::write(here.join("ready"), "echo it goes on\n").unwrap();
            std::fs::rename(here.join("ready"), &go).unwrap();
            crate::patience::until("the program's line", Duration::from_millis(5), || {
                on.app.drain_pane_output();
                drawn(&mut on.app).contains("it goes on")
            });
            slow.let_go();
            land_file(on);
            assert_eq!(
                title(on),
                if name.contains("link") {
                    "1link"
                } else {
                    "z.txt"
                }
            );
            assert_eq!(slow.reads_on_this_thread(), 0, "{name}");
        });
    }
}

/// `Esc` gives up at once, and the late answer opens nothing.
#[test]
fn esc_gives_a_file_up_and_its_late_read_opens_nothing() {
    for (name, open) in OPENERS {
        with_loop(|on| {
            let slow = ReadWatch::holding(&z(on));
            open(on);
            until_read(on, &slow);
            on.press(KeyCode::Esc);
            let gave_up = on.said().to_owned();
            assert!(
                gave_up.starts_with("cancelled opening"),
                "{name}: {gave_up}"
            );
            on.keys("G");
            let at = on.app.state.cur().cursor.index;
            assert_eq!(at, on.app.state.cur().rows.len() - 1, "{name}: the list's");
            slow.let_go();
            on.land();
            assert!(pager(on).is_none(), "{name}");
            assert_eq!(on.said(), "", "{name}: nothing is said of it");
        });
    }
}

/// What is typed right after `Enter` is for the file's view.
#[test]
fn keys_typed_as_a_file_opens_are_its_views() {
    with_loop(|on| {
        write_lines(&z(on), 400);
        let slow = ReadWatch::holding(&z(on));
        enter(on);
        on.keys("G");
        slow.let_go();
        land_file(on);
        on.settle();
        assert!(pager(on).expect("a pager").scroll > 300);
        on.keys("q");

        enter(on);
        on.keys("/line 77\n");
        land_file(on);
        on.settle();
        let view = pager(on).expect("a pager");
        let hit = view.current_hit_line().expect("a search is on");
        assert_eq!(view.lines[hit].to_string(), "line 77");
        on.keys("q");

        enter(on);
        on.keys("q");
        land_file(on);
        on.settle();
        assert!(pager(on).is_none(), "`q` closed it");
        assert!(!on.app.state.should_quit);
    });
}

/// So are they by every other way in: `q` closes the view, not spyc.
#[test]
fn a_q_typed_as_a_file_opens_is_its_views_by_every_way_in() {
    for (name, open) in OPENERS {
        with_loop(|on| {
            let slow = ReadWatch::holding(&z(on));
            open(on);
            until_read(on, &slow);
            on.keys("q");
            assert!(!on.app.state.should_quit, "{name}: the list took it");
            slow.let_go();
            land_file(on);
            on.settle();
            assert!(pager(on).is_none(), "{name}: `q` closed it");
            assert!(!on.app.state.should_quit, "{name}");
            assert_eq!(on.said(), "", "{name}: no key was dropped");
        });
    }
}

/// A file that is there is drawn once, open.
#[test]
fn a_fast_file_is_drawn_once() {
    with_loop(|on| {
        on.on(&z(on));
        on.ctx.draw = crate::app::run::Draw::default();
        on.keys("\n");
        assert!(!on.ctx.draw.is_dirty(), "a frame without the file");
        on.land();
        assert!(on.ctx.draw.is_dirty());
        assert_eq!(title(on), "z.txt");
        assert!(!pager(on).expect("a pager").lines.is_empty());
    });
}

/// The prompt row says which file it waits for, once it has been a while.
#[test]
fn a_slow_file_is_named_after_a_while() {
    with_loop(|on| {
        let now = on.ctx.last_refresh;
        let slow = ReadWatch::holding(&z(on));
        enter(on);
        assert!(!on.app.settle_folder_notice(now, &mut on.ctx));
        let due = on.ctx.scheduler.next().expect("a wake for the notice");
        assert!(!drawn(&mut on.app).contains("Esc gives up"));
        assert!(on.app.settle_folder_notice(due, &mut on.ctx));
        assert_eq!(on.ctx.scheduler.next(), None, "nothing ticks");
        let notice = on.app.folder_notice().unwrap_or_default();
        assert!(notice.starts_with("reading (Esc gives up): "), "{notice}");
        assert!(notice.ends_with("z.txt"), "{notice}");
        slow.let_go();
        land_file(on);
        assert_eq!(on.app.folder_notice(), None);
    });
}

/// A file given up for another isn't shown over it.
#[test]
fn a_late_file_doesnt_take_the_place_of_the_next() {
    with_loop(|on| {
        let next = on.here.join("next.txt");
        std::fs::write(&next, "next\n").unwrap();
        on.app.state.refresh_listing();
        let slow = ReadWatch::holding(&z(on));
        enter(on);
        slow.until_held();
        on.press(KeyCode::Esc);
        on.on(&next);
        on.keys("\n");
        land_file(on);
        assert_eq!(title(on), "next.txt");
        slow.let_go();
        on.land();
        assert_eq!(title(on), "next.txt");
    });
}

/// Nor one whose column moved, whose project isn't in view, or that lands once
/// the user has asked to leave.
#[test]
fn a_late_file_opens_only_where_it_was_asked_for() {
    let leave: [(&str, Open); 3] = [
        ("the column moved", |on| {
            let other = on.other();
            on.app.state.chdir(&other).unwrap();
        }),
        ("another project", |on| {
            let other = on.other();
            let y = on.app.add_test_project(&other);
            on.app.make_active(y);
        }),
        ("a quit", |on| on.app.state.should_quit = true),
    ];
    for (name, leaves) in leave {
        with_loop(|on| {
            let slow = ReadWatch::holding(&z(on));
            enter(on);
            slow.until_held();
            leaves(on);
            slow.let_go();
            on.land();
            for project in on.app.view.projects.values() {
                assert!(project.pager.is_none(), "{name}");
            }
        });
    }
}

/// The file goes, grows or turns into a folder as it is read.
#[test]
fn a_file_that_changes_as_it_opens_is_told_as_it_is() {
    with_loop(|on| {
        let path = z(on);
        let slow = ReadWatch::holding(&path);
        enter(on);
        slow.until_held();
        write_lines(&path, 90);
        slow.let_go();
        land_file(on);
        assert_eq!(pager(on).expect("a pager").lines.len(), 90);
        on.keys("q");
        drop(slow);

        let slow = ReadWatch::holding(&path);
        enter(on);
        slow.until_held();
        std::fs::remove_file(&path).unwrap();
        slow.let_go();
        land_file(on);
        assert!(pager(on).is_none());
        assert!(on.said().contains("z.txt"), "{}", on.said());
        drop(slow);

        std::fs::write(&path, "again\n").unwrap();
        on.app.state.refresh_listing();
        let slow = ReadWatch::holding(&path);
        enter(on);
        slow.until_held();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        slow.let_go();
        land_file(on);
        assert!(pager(on).is_none());
        assert!(on.said().contains("z.txt"), "{}", on.said());
    });
}

/// An image is looked at off the loop, and `Esc` gives that up too.
#[test]
fn an_image_is_told_from_a_text_off_the_loop() {
    with_loop(|on| {
        let png = super::super::project_landings::write_png(&on.here);
        on.app.state.refresh_listing();
        let slow = ReadWatch::holding(&png);
        on.on(&png);
        on.keys("\n");
        slow.until_held();
        slow.let_go();
        let results = &mut on.app.runtime.file_results;
        crate::patience::until("the look", Duration::from_millis(1), || {
            results.any(|(_, outcome)| !outcome.changes_nothing())
        });
        let (_, effects) = on.app.apply_file_outcomes();
        assert!(matches!(&effects[..], [Effect::OpenImage(op)] if op.path == png));
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// `^s |` keeps the list's keys the list's, and opens no split before there is
/// something in it.
#[test]
fn the_split_waits_for_its_file_and_the_list_goes_on() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&z(on));
        split(on);
        slow.until_held();
        assert!(
            on.app.state.active_project().vsplit.is_none(),
            "a blank split"
        );
        on.keys("k");
        let col = on.app.state.cur();
        assert_ne!(col.rows[col.cursor.index].path, z(on), "`k` moves");
        slow.let_go();
        on.land();
        assert!(on.app.state.active_project().vsplit.is_some());
        let preview = on.app.view.project().right_pager.as_ref();
        assert_eq!(preview.expect("a preview").title, "z.txt");
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// `Esc`, or `^s |` again, gives the split's file up.
#[test]
fn a_split_given_up_never_opens() {
    let gives_up: [Open; 2] = [|on| on.press(KeyCode::Esc), split];
    for gives_up in gives_up {
        with_loop(|on| {
            let slow = ReadWatch::holding(&z(on));
            split(on);
            slow.until_held();
            gives_up(on);
            assert!(on.said().starts_with("cancelled opening"), "{}", on.said());
            slow.let_go();
            on.land();
            assert!(on.app.state.active_project().vsplit.is_none());
            assert!(on.app.view.project().right_pager.is_none());
        });
    }
}

/// `m` on a table reads its file again, off the loop. `Esc` leaves the table.
#[test]
fn a_table_turned_to_text_leaves_the_loop_free() {
    with_loop(|on| {
        let csv = on.here.join("a.csv");
        std::fs::write(&csv, "id,name\n1,Ann\n2,Bob\n").unwrap();
        on.app.state.refresh_listing();
        on.on(&csv);
        on.keys("\n");
        land_file(on);
        let is_table = |on: &Loop| pager(on).expect("a pager").table.is_some();
        assert!(is_table(on), "premise: a table");
        for gives_up in [true, false] {
            let slow = ReadWatch::holding(&csv);
            on.keys("m");
            slow.until_held();
            assert!(is_table(on));
            if gives_up {
                on.press(KeyCode::Esc);
            }
            slow.let_go();
            on.land();
            assert_eq!(is_table(on), gives_up);
            assert_eq!(slow.reads_on_this_thread(), 0);
        }
    });
}

/// What an archive's name led to: a member, and a file that is no archive.
#[test]
fn a_member_and_a_false_archive_are_read_off_the_loop() {
    with_loop(|on| {
        let fake = on.here.join("fake.zip");
        std::fs::write(&fake, "no archive\n").unwrap();
        on.app.state.refresh_listing();
        let read = ReadWatch::counting(&fake);
        on.on(&fake);
        on.keys("\n");
        crate::patience::until("the file", Duration::from_millis(1), || {
            on.pass();
            pager(on).is_some()
        });
        assert_eq!(title(on), "fake.zip");
        assert!(read.reads() > 0, "premise");
        assert_eq!(read.reads_on_this_thread(), 0);
        on.keys("q");

        let zip = on.here.join("true.zip");
        build_zip(&zip);
        on.app.state.refresh_listing();
        on.on(&zip);
        on.keys("\n");
        crate::patience::until("the mount", Duration::from_millis(1), || {
            on.pass();
            on.dir() == zip
        });
        on.on(&zip.join("README.md"));
        on.keys("\n");
        crate::patience::until("the member", Duration::from_millis(1), || {
            on.pass();
            pager(on).is_some()
        });
        assert_eq!(title(on), "README.md");
    });
}

/// What is typed as a member opens that was extracted before is for its view,
/// as for a file outside an archive.
#[test]
fn keys_typed_as_an_extracted_member_opens_are_its_views() {
    with_loop(|on| {
        let zip = on.here.join("true.zip");
        build_zip(&zip);
        on.app.state.refresh_listing();
        on.on(&zip);
        on.keys("\n");
        crate::patience::until("the mount", Duration::from_millis(1), || {
            on.pass();
            on.dir() == zip
        });
        on.on(&zip.join("README.md"));
        on.keys("\n");
        crate::patience::until("the member", Duration::from_millis(1), || {
            on.pass();
            pager(on).is_some()
        });
        on.keys("q");
        on.keys("\nq");
        assert!(!on.app.state.should_quit, "`q` is the view's");
        land_file(on);
        on.settle();
        assert!(pager(on).is_none(), "`q` closed it");
        assert!(!on.app.state.should_quit);
    });
}

/// `gb` on a file whose repository doesn't answer leaves the loop free: the
/// blame is made on a worker, and comes once the disk has.
#[test]
fn a_blame_leaves_the_loop_free() {
    use crate::app::state::Side;
    use crate::git::test_support::run_git;
    with_loop(|on| {
        let here = on.here.clone();
        run_git(&here, &["init", "-q", "--initial-branch=main"]);
        run_git(&here, &["add", "z.txt"]);
        run_git(&here, &["commit", "-q", "-m", "z"]);
        on.app.state.update_repo_root(Side::Left, &here);
        let info = on.app.state.compute_git_info_fast(Side::Left);
        on.app.state.cur_mut().git.info = info;
        on.on(&z(on));
        let slow = ReadWatch::holding_looks(&here);
        on.keys("gb");
        slow.until_held();
        assert_eq!(slow.reads_on_this_thread(), 0);
        assert!(pager(on).is_none(), "an empty view");
        slow.let_go();
        crate::patience::until("the blame", Duration::from_millis(5), || {
            on.app.drain_pending_git_view();
            title(on).contains("git blame")
        });
    });
}
