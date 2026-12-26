//! What changes on disk in the folder of the column without the keyboard is
//! listed there, with its git marks, as it is in the user's own.

use super::jumps::{land_all, open_b};
use super::*;
use crate::app::state::Side;
use crate::git::test_support::run_git;

/// Where the two columns stand, each in a folder that holds an `o.txt`.
#[derive(Clone, Copy, Debug)]
enum Stand {
    OneRepository,
    TwoRepositories,
    OneFolder,
    BInsideA,
    AInsideB,
    /// `b` in a folder that `a`'s repository ignores.
    BIgnored,
    NoRepository,
}

const STANDS: [Stand; 7] = [
    Stand::OneRepository,
    Stand::TwoRepositories,
    Stand::OneFolder,
    Stand::BInsideA,
    Stand::AInsideB,
    Stand::BIgnored,
    Stand::NoRepository,
];

fn repository(at: &Path, folders: &[&str]) {
    for folder in std::iter::once(&"").chain(folders) {
        let dir = at.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("o.txt"), "text\n").unwrap();
    }
    std::fs::write(at.join(".gitignore"), "/ignored/\n").unwrap();
    run_git(at, &["init", "-q", "--initial-branch=main"]);
    run_git(at, &["add", "-A"]);
    run_git(at, &["commit", "-q", "-m", "first"]);
}

/// The folders of `a` and `b`.
fn folders(root: &Path, stand: Stand) -> [PathBuf; 2] {
    let (one, two) = (root.join("one"), root.join("two"));
    let (x, y) = (one.join("x"), one.join("y"));
    repository(&one, &["x", "y", "ignored"]);
    match stand {
        Stand::OneRepository => [x, y],
        Stand::TwoRepositories => {
            repository(&two, &[]);
            [one, two]
        }
        Stand::OneFolder => [x.clone(), x],
        Stand::BInsideA => [one, x],
        Stand::AInsideB => [x, one],
        Stand::BIgnored => [one.clone(), one.join("ignored")],
        Stand::NoRepository => {
            let sub = root.join("here/sub");
            std::fs::write(sub.join("o.txt"), "text\n").unwrap();
            [sub, root.join("other")]
        }
    }
}

/// Open both columns where they `stand`, with the keyboard in `user`'s.
fn two_columns(on: &mut Loop, stand: Stand, user: Side) -> [PathBuf; 2] {
    let root = on.here.parent().unwrap().to_path_buf();
    let [a, b] = folders(&root, stand);
    on.keys(&format!(":cd {}\n", a.display()));
    land_all(on);
    open_b(on, &b);
    land_all(on);
    keyboard_to(on, user);
    assert_eq!(dir_of(on, Side::Left), a, "premise");
    assert_eq!(dir_of(on, Side::Right), b, "premise");
    [a, b]
}

fn keyboard_to(on: &mut Loop, side: Side) {
    on.ctrl('a');
    on.keys(match side {
        Side::Left => "a",
        Side::Right => "b",
    });
    on.app.view.focus_chord_completed = None;
    assert_eq!(on.app.state.focused_side(), side, "premise");
}

fn dir_of(on: &Loop, side: Side) -> PathBuf {
    on.app.state.col(side).listing.dir.clone()
}

/// The watcher tells of a change to `paths`.
fn heard(on: &mut Loop, paths: Vec<PathBuf>) {
    let event = notify::Event::new(notify::EventKind::Any);
    let event = paths.into_iter().fold(event, notify::Event::add_path);
    on.ctx.fs_pending.push(event);
}

/// Pass the loop once for each of `seconds` after `start`, so that each
/// debounce and each git poll runs, and take what they read.
fn pass_through(on: &mut Loop, start: std::time::Instant, seconds: std::ops::Range<u64>) {
    for second in seconds {
        let now = start + Duration::from_secs(second);
        on.app.ingest_fs_and_maybe_refresh(now, &mut on.ctx);
        on.app.poll_git_cadence(now, &mut on.ctx);
        crate::patience::until("the reads to land", Duration::from_millis(1), || {
            on.pass();
            let runtime = &on.app.runtime;
            !runtime.listing_refresh.inflight && runtime.project().relists.is_empty()
        });
    }
}

/// What a column shows: its rows, each with whether it is a ghost, and its git
/// marks.
#[derive(Debug, PartialEq)]
struct Shown {
    rows: Vec<(String, bool)>,
    marks: Vec<String>,
}

impl Shown {
    fn lists(&self, name: &str) -> bool {
        self.rows.iter().any(|(row, ghost)| row == name && !ghost)
    }
}

fn shown(on: &Loop, side: Side) -> Shown {
    let col = on.app.state.col(side);
    let rows = col.rows.iter();
    let marks = col.git.files.iter().map(|mark| format!("{mark:?}"));
    let mut marks: Vec<_> = marks.collect();
    marks.sort();
    Shown {
        rows: rows.map(|row| (row.display.clone(), row.deleted)).collect(),
        marks,
    }
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Made,
    Removed,
    Renamed,
}

impl Change {
    /// Make it in `dir`. Returns the paths a watcher names.
    fn make(self, dir: &Path) -> Vec<PathBuf> {
        let (old, new) = (dir.join("o.txt"), dir.join("new.txt"));
        match self {
            Self::Made => {
                std::fs::write(&new, "").unwrap();
                vec![new]
            }
            Self::Removed => {
                std::fs::remove_file(&old).unwrap();
                vec![old]
            }
            Self::Renamed => {
                std::fs::rename(&old, &new).unwrap();
                vec![old, new]
            }
        }
    }

    /// Whether `o.txt` and `new.txt` are there after it.
    const fn leaves(self) -> [bool; 2] {
        match self {
            Self::Made => [true, true],
            Self::Removed => [false, false],
            Self::Renamed => [false, true],
        }
    }
}

/// A file made, removed or renamed in the other column's folder shows there,
/// marks and all, and leaves nothing for `^L` to find in either.
#[test]
fn a_change_in_the_other_columns_folder_is_listed() {
    let mut wrong = Vec::new();
    for stand in STANDS {
        for (user, there) in [(Side::Left, Side::Right), (Side::Right, Side::Left)] {
            for change in [Change::Made, Change::Removed, Change::Renamed] {
                with_loop(|on| {
                    two_columns(on, stand, user);
                    let start = on.ctx.last_refresh;
                    pass_through(on, start, 0..3);
                    assert!(shown(on, there).lists("o.txt"), "premise");

                    heard(on, change.make(&dir_of(on, there)));
                    pass_through(on, start, 3..7);
                    let got = [user, there].map(|side| shown(on, side));
                    on.ctrl('l');
                    pass_through(on, start, 7..10);
                    let after = [user, there].map(|side| shown(on, side));

                    let lists = ["o.txt", "new.txt"].map(|name| got[1].lists(name));
                    if lists != change.leaves() || got != after {
                        wrong.push(format!(
                            "{stand:?}, {change:?}, the user in {user:?}: {got:?}, `^L`: {after:?}"
                        ));
                    }
                });
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The user goes to the other column after a change is heard in the one they
/// leave, before the refresh starts or while its read is out.
#[test]
fn a_change_heard_as_the_user_leaves_the_column_is_listed() {
    for read_is_out in [false, true] {
        with_loop(|on| {
            let [a, _] = two_columns(on, Stand::NoRepository, Side::Left);
            let start = on.ctx.last_refresh;
            pass_through(on, start, 0..3);
            heard(on, Change::Made.make(&a));
            let then = |second| start + Duration::from_secs(second);
            on.app.ingest_fs_and_maybe_refresh(then(3), &mut on.ctx);
            let slow = ReadWatch::holding(&a);
            if read_is_out {
                on.app.ingest_fs_and_maybe_refresh(then(4), &mut on.ctx);
                slow.until_held();
            }
            keyboard_to(on, Side::Right);
            slow.let_go();
            pass_through(on, start, 5..9);
            let shown = shown(on, Side::Left);
            assert!(shown.lists("new.txt"), "read out: {read_is_out}, {shown:?}");
        });
    }
}

/// `a`'s disk is slow to answer. What changes in `b`, where the user is by
/// then, waits for it no longer, and is there once they have gone back.
#[test]
fn a_read_out_for_one_column_holds_up_no_change_in_the_other() {
    with_loop(|on| {
        let [a, b] = two_columns(on, Stand::NoRepository, Side::Left);
        let start = on.ctx.last_refresh;
        pass_through(on, start, 0..3);
        let then = |second| start + Duration::from_secs(second);
        heard(on, Change::Made.make(&a));
        on.app.ingest_fs_and_maybe_refresh(then(3), &mut on.ctx);
        let slow = ReadWatch::holding(&a);
        on.app.ingest_fs_and_maybe_refresh(then(4), &mut on.ctx);
        slow.until_held();

        keyboard_to(on, Side::Right);
        heard(on, Change::Made.make(&b));
        on.app.ingest_fs_and_maybe_refresh(then(5), &mut on.ctx);
        on.app.ingest_fs_and_maybe_refresh(then(6), &mut on.ctx);
        keyboard_to(on, Side::Left);
        slow.let_go();
        pass_through(on, start, 7..10);
        for side in [Side::Left, Side::Right] {
            let shown = shown(on, side);
            assert!(shown.lists("new.txt"), "{side:?}, {shown:?}");
        }
    });
}

/// Neither column of a project out of view is watched: each shows what changed
/// once the project is back in view, whichever has the keyboard.
#[test]
fn a_change_in_a_project_out_of_view_is_listed_in_both_columns() {
    for user in [Side::Left, Side::Right] {
        with_loop(|on| {
            let dirs = two_columns(on, Stand::OneRepository, user);
            let start = on.ctx.last_refresh;
            pass_through(on, start, 0..3);
            let x = on.app.state.active;
            let elsewhere = on.other();
            let y = on.app.add_test_project(&elsewhere);
            on.app.switch_project(y);
            for dir in &dirs {
                Change::Renamed.make(dir);
            }
            pass_through(on, start, 3..5);
            on.app.switch_project(x);
            pass_through(on, start, 5..9);
            for side in [Side::Left, Side::Right] {
                let shown = shown(on, side);
                let lists = ["o.txt", "new.txt"].map(|name| shown.lists(name));
                assert_eq!(lists, [false, true], "{side:?}, {shown:?}");
                assert!(!shown.marks.is_empty(), "{side:?}, {shown:?}");
            }
        });
    }
}

/// The other column's folder is read once for a change in it and not at all
/// for one elsewhere, and then nothing more is due.
#[test]
fn the_other_columns_folder_is_read_only_for_a_change_in_it() {
    with_loop(|on| {
        let [a, b] = two_columns(on, Stand::NoRepository, Side::Left);
        let start = on.ctx.last_refresh;
        pass_through(on, start, 0..3);
        let reads = ReadWatch::counting(&b);
        heard(on, Change::Made.make(&a));
        pass_through(on, start, 3..7);
        assert!(shown(on, Side::Left).lists("new.txt"), "premise");
        assert_eq!(reads.reads(), 0, "for a change in the other");

        heard(on, Change::Made.make(&b));
        pass_through(on, start, 7..12);
        assert_eq!(reads.reads(), 1, "for one change");
        assert_eq!(on.ctx.scheduler.next(), None, "a wake is still due");
    });
}
