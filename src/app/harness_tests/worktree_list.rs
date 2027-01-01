//! `W l` as the user drives it while its trees are still being dated. A FIFO
//! as a tree's `.gitignore` stands in for a disk that doesn't answer: the walk
//! stops as it opens it, until the test lets it go.

use super::*;
use crate::fork_lock::Fork as _;
use crate::git::test_support::run_git;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Set `path`'s modification time to `secs` ago, never opening it.
fn aged(path: &Path, secs: u64) {
    dated(path, crate::sysinfo::epoch_secs() - secs);
}

/// Set `path`'s modification time to `at`, never opening it.
fn dated(path: &Path, at: u64) {
    use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, utimensat};
    let at = Timespec {
        tv_sec: i64::try_from(at).unwrap(),
        tv_nsec: 0,
    };
    let times = Timestamps {
        last_access: at,
        last_modification: at,
    };
    utimensat(CWD, path, &times, AtFlags::SYMLINK_NOFOLLOW).unwrap();
}

/// A repository and its linked worktrees, each on the branch of its name.
pub(super) struct Trees {
    base: PathBuf,
    pub(super) repo: PathBuf,
    /// Dropped last, once each held walk has been let go.
    _tmp: tempfile::TempDir,
}

/// A `.gitignore` no read of which ends before the test lets it go.
pub(super) struct Silent {
    fifo: PathBuf,
    /// When the tree's newest file was written. By the clock as the tree went
    /// silent: the list's own is of its opening, so a file aged after that
    /// would be younger than the list says for good.
    files: u64,
}

impl Silent {
    /// A handle to it when a walk has come to it, which stays held there
    /// while the handle is open.
    fn reached(&self) -> Option<std::fs::File> {
        use std::os::unix::fs::FileTypeExt as _;
        let meta = std::fs::symlink_metadata(&self.fifo).ok()?;
        if !meta.file_type().is_fifo() {
            return None;
        }
        std::fs::File::options()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&self.fifo)
            .ok()
    }

    /// Wait for a walk to come to it.
    pub(super) fn until_reached(&self) -> std::fs::File {
        self.until_reached_as(|| ())
    }

    /// [`Self::until_reached`], with `pass` run between the looks.
    pub(super) fn until_reached_as(&self, mut pass: impl FnMut()) -> std::fs::File {
        let mut held = None;
        crate::patience::until(
            "a walk to come to the silent tree",
            Duration::from_millis(5),
            || {
                pass();
                held = self.reached();
                held.is_some()
            },
        );
        held.unwrap()
    }

    /// Have the disk answer the walk `held` there, and any after it.
    fn answer(&self, held: std::fs::File) {
        let tree = self.fifo.parent().unwrap();
        let plain = tree.with_extension("plain");
        std::fs::write(&plain, "").unwrap();
        dated(&plain, self.files);
        std::fs::rename(&plain, &self.fifo).unwrap();
        dated(tree, self.files);
        drop(held);
    }
}

impl Drop for Silent {
    /// Let go whatever still waits there, so a failed test leaves no thread.
    fn drop(&mut self) {
        while self.reached().is_some() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Trees {
    pub(super) fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        run_git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("f.txt"), "v1\n").unwrap();
        run_git(&repo, &["add", "f.txt"]);
        run_git(&repo, &["commit", "-m", "c1"]);
        Self {
            base,
            repo,
            _tmp: tmp,
        }
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.base.join("trees").join(name)
    }

    /// A worktree `name` whose git records were written `records` seconds ago
    /// and whose newest file `files` seconds ago.
    pub(super) fn add(&self, name: &str, records: u64, files: u64) {
        let path = self.path(name);
        run_git(
            &self.repo,
            &["worktree", "add", &path.display().to_string(), "-b", name],
        );
        let admin = self
            .repo
            .join(".git/worktrees")
            .join(path.file_name().unwrap());
        for record in ["HEAD", "index", "logs/HEAD"] {
            aged(&admin.join(record), records);
        }
        aged(&path.join("f.txt"), files);
        aged(&path, files);
    }

    /// Have the disk under `name`, whose newest file is `files` seconds old,
    /// stop answering.
    pub(super) fn silence(&self, name: &str, files: u64) -> Silent {
        let fifo = self.path(name).join(".gitignore");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap();
        assert!(made.success());
        let files = crate::sysinfo::epoch_secs() - files;
        dated(&fifo, files);
        dated(&self.path(name), files);
        Silent { fifo, files }
    }

    /// `test`, in a spyc whose column is in the main worktree.
    fn driven(&self, test: impl FnOnce(&mut App)) {
        crate::state::with_state_root(&self.base.join("state"), || {
            test(&mut App::test_app(self.repo.clone()));
        });
    }
}

/// The list's rows, as drawn; none while it isn't open.
pub(super) fn rows(app: &App) -> Vec<String> {
    rows_in(app, app.state.active)
}

/// [`rows`] of the list open in `project`, in view or not.
fn rows_in(app: &App, project: state::ProjectId) -> Vec<String> {
    let pager = app.view.projects[&project].pager.as_ref();
    pager
        .filter(|view| view.picker == Some(crate::ui::pager::PickerKind::Worktrees))
        .map_or_default(|view| view.lines.iter().map(ToString::to_string).collect())
}

/// The branch each of `rows` shows, from the top.
pub(super) fn branches(rows: &[String]) -> Vec<&str> {
    rows.iter()
        .map(|row| row.split_whitespace().nth(1).unwrap())
        .collect()
}

/// The row of the branch `name`.
fn row_of(app: &App, name: &str) -> String {
    let rows = rows(app);
    let at = branches(&rows).iter().position(|b| *b == name);
    rows[at.unwrap_or_else(|| panic!("no {name} in {rows:#?}"))].clone()
}

pub(super) fn is_dated(row: &str) -> bool {
    row.contains(" ago ")
}

fn cursor_row(app: &App) -> String {
    let pager = app.view.project().pager.as_ref().expect("the list is open");
    rows(app)[pager.picker_cursor.expect("a cursor")].clone()
}

/// Land what the workers send as the loop does, until `done`.
fn land(app: &mut App, what: &str, mut done: impl FnMut(&App) -> bool) {
    let mut patience = crate::patience::Patience::new(what);
    while !done(app) {
        patience.tick(|| format!("{:#?}", rows(app)));
        app.apply_worktree_rows();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Press `W l` and land its list once every time is in, no clock looked at.
fn open_whole(app: &mut App) {
    app.worktree_list();
    land(app, "the list", |app| !rows(app).is_empty());
}

/// Whether the list says that its rows are out of order, and the key for that.
fn says_unsorted(app: &App) -> bool {
    let said = title(app).contains("not by time");
    assert_eq!(super::list_headers::keys(app).contains("s sort"), said);
    said
}

fn title(app: &App) -> &str {
    &app.view.project().pager.as_ref().expect("the list").title
}

/// Press `W l` and land its list, however long its trees take.
fn open_list(app: &mut App) {
    app.worktree_list();
    assert!(app.land_worktree_rows(), "the list waits for its trees");
    assert!(!rows(app).is_empty(), "{:?}", app.flash_text());
}

fn type_keys(app: &mut App, keys: &str) {
    for c in keys.chars() {
        let code = if c == '\n' {
            KeyCode::Enter
        } else {
            KeyCode::Char(c)
        };
        app.handle_key(KeyEvent::new(code, KeyModifiers::empty()))
            .unwrap();
        app.land_open_folders();
    }
}

/// #2774: the list opens without a tree looked at, and one on a disk that
/// doesn't answer keeps no other row waiting. Its own is dated once it does.
#[test]
fn a_silent_tree_holds_up_its_own_row_alone() {
    let trees = Trees::new();
    for (name, age) in [("a", 7_200), ("b", 10_800), ("c", 14_400)] {
        trees.add(name, age, age);
    }
    let silent = trees.silence("a", 7_200);
    trees.driven(|app| {
        open_list(app);
        let held = silent.until_reached();
        land(app, "every other row's time", |app| {
            ["main", "b", "c"].iter().all(|n| is_dated(&row_of(app, n)))
        });
        let row = row_of(app, "a");
        assert!(row.contains('…') && !is_dated(&row), "{row}");
        silent.answer(held);
        land(app, "the silent row's time", |app| {
            row_of(app, "a").contains(" 2h ago ")
        });
    });
}

/// However many trees are on a disk that doesn't answer, a few threads wait
/// on it, and a tree elsewhere is dated all the same, though it comes last.
#[test]
fn many_silent_trees_hold_a_few_threads_and_no_other_tree() {
    let trees = Trees::new();
    let names: Vec<String> = (0..24).map(|i| format!("t{i:02}")).collect();
    let silent: Vec<Silent> = names
        .iter()
        .map(|name| {
            trees.add(name, 7_200, 7_200);
            trees.silence(name, 7_200)
        })
        .collect();
    trees.add("far/away", 90_000, 90_000);
    trees.driven(|app| {
        open_list(app);
        land(app, "the time of the tree elsewhere", |app| {
            is_dated(&row_of(app, "far/away"))
        });
        let mut held = Vec::new();
        for _ in 0..400 {
            for (i, tree) in silent.iter().enumerate() {
                if !held.iter().any(|(at, _)| *at == i) {
                    held.extend(tree.reached().map(|file| (i, file)));
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            (1..=16).contains(&held.len()),
            "{} threads wait on the silent disk",
            held.len()
        );
    });
}

/// A tree whose records are newer than any other's and one whose files are, so
/// that the order the records give is not the true one.
fn two_that_change_places() -> Trees {
    let trees = Trees::new();
    trees.add("by-its-records", 7_200, 90_000);
    trees.add("by-its-files", 90_000, 3_700);
    trees
}

/// Once drawn no row moves by itself: a number read off the list opens the
/// worktree it was read for, with no key pressed, one, or the wheel turned.
#[test]
fn no_row_moves_once_drawn_whatever_lands() {
    for touch in ["nothing", "a key", "the wheel"] {
        let trees = two_that_change_places();
        let silent = trees.silence("by-its-files", 3_700);
        trees.driven(|app| {
            open_list(app);
            let held = silent.until_reached();
            let before = rows(app);
            assert_eq!(
                branches(&before),
                ["main", "by-its-records", "by-its-files"]
            );
            match touch {
                "a key" => type_keys(app, "j"),
                "the wheel" => {
                    let turned = crossterm::event::MouseEvent {
                        kind: crossterm::event::MouseEventKind::ScrollDown,
                        column: 0,
                        row: 0,
                        modifiers: KeyModifiers::NONE,
                    };
                    app.wheel_over_pager(turned, app.active_pager_slot(), 1);
                }
                _ => {}
            }
            silent.answer(held);
            land(app, "every time", |app| {
                rows(app).iter().all(|r| is_dated(r))
            });
            for _ in 0..200 {
                app.apply_worktree_rows();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(branches(&rows(app)), branches(&before), "after {touch}");
            type_keys(app, "2\n");
            assert_eq!(
                app.state.cur().listing.dir,
                trees.path("by-its-records"),
                "after {touch}"
            );
        });
    }
}

/// With another order true than the one drawn the title says which key sorts
/// the list, and it does, the cursor staying on its tree.
#[test]
fn a_key_sorts_the_list_and_the_cursor_goes_with_its_tree() {
    let trees = two_that_change_places();
    let silent = trees.silence("by-its-files", 3_700);
    trees.driven(|app| {
        app.state
            .chdir_side(state::Side::Left, &trees.path("by-its-records"))
            .unwrap();
        open_list(app);
        let held = silent.until_reached();
        assert!(!says_unsorted(app), "{}", title(app));
        assert!(cursor_row(app).contains("← current"));
        silent.answer(held);
        land(app, "the title to say so", says_unsorted);
        assert_eq!(
            branches(&rows(app)),
            ["main", "by-its-records", "by-its-files"]
        );
        type_keys(app, "s");
        assert_eq!(
            branches(&rows(app)),
            ["main", "by-its-files", "by-its-records"]
        );
        assert!(cursor_row(app).contains("← current"), "{}", cursor_row(app));
        assert!(rows(app)[2].contains("[3]"), "{:#?}", rows(app));
        assert!(!says_unsorted(app), "{}", title(app));
        type_keys(app, "2\n");
        assert_eq!(app.state.cur().listing.dir, trees.path("by-its-files"));
    });
}

/// The list waits a moment for its times: when all are in by then, it is first
/// drawn whole and in the true order.
#[test]
fn with_every_time_in_the_list_is_first_drawn_in_the_true_order() {
    let trees = two_that_change_places();
    trees.driven(|app| {
        open_whole(app);
        let rows = rows(app);
        assert!(rows.iter().all(|row| is_dated(row)), "{rows:#?}");
        assert_eq!(branches(&rows), ["main", "by-its-files", "by-its-records"]);
        assert!(!says_unsorted(app), "{}", title(app));
    });
}

/// The next `W l` begins in the order the last one found, though it shows no
/// time before the walk has said so again.
#[test]
fn the_next_list_opens_in_the_order_last_known() {
    let trees = two_that_change_places();
    trees.driven(|app| {
        open_list(app);
        land(app, "every time", |app| {
            rows(app).iter().all(|r| is_dated(r))
        });
        type_keys(app, "q");
        let silent = trees.silence("by-its-files", 3_700);
        open_list(app);
        let _held = silent.until_reached();
        assert_eq!(
            branches(&rows(app)),
            ["main", "by-its-files", "by-its-records"]
        );
        let row = row_of(app, "by-its-files");
        assert!(row.contains('…') && !is_dated(&row), "{row}");
    });
}

/// A time that lands moves no column, however old the tree.
#[test]
fn the_time_of_a_very_old_tree_moves_no_column() {
    let trees = Trees::new();
    let old = 20_000 * 86_400;
    trees.add("old", old, old);
    let silent = trees.silence("old", old);
    trees.driven(|app| {
        open_list(app);
        let held = silent.until_reached();
        let path = |app: &App| {
            let row = row_of(app, "old");
            row[..row.find("/trees/").unwrap()].chars().count()
        };
        let before = path(app);
        silent.answer(held);
        land(app, "its time", |app| is_dated(&row_of(app, "old")));
        assert_eq!(path(app), before, "{:#?}", rows(app));
    });
}

/// Two records of git's for one folder, as a tree removed by hand leaves once
/// another is moved to its place and `git worktree repair` run there: each has
/// a row, and each row its time.
#[test]
fn two_records_of_one_folder_are_both_dated() {
    let trees = Trees::new();
    trees.add("one", 7_200, 7_200);
    trees.add("two", 7_200, 7_200);
    std::fs::remove_dir_all(trees.path("one")).unwrap();
    std::fs::rename(trees.path("two"), trees.path("one")).unwrap();
    run_git(&trees.path("one"), &["worktree", "repair"]);
    trees.driven(|app| {
        open_list(app);
        assert_eq!(rows(app).len(), 3, "{:#?}", rows(app));
        land(app, "every row's time", |app| {
            rows(app).iter().all(|row| is_dated(row))
        });
    });
}

/// A tree elsewhere is dated each time the list opens, though the walks of a
/// silent folder that an earlier list began are still held.
#[test]
fn a_silent_folder_holds_back_no_tree_elsewhere_however_often_the_list_opens() {
    let trees = Trees::new();
    let silent: Vec<Silent> = (0..20)
        .map(|i| {
            let name = format!("t{i:02}");
            trees.add(&name, 7_200, 7_200);
            trees.silence(&name, 7_200)
        })
        .collect();
    trees.add("far/away", 90_000, 90_000);
    trees.driven(|app| {
        for _ in 0..3 {
            open_list(app);
            land(app, "the time of the tree elsewhere", |app| {
                is_dated(&row_of(app, "far/away"))
            });
            // Until every tree is dated or waits on the silent folder.
            land(app, "the list to settle", |app| {
                let list = app.view.project().worktree_list.as_ref();
                list.is_some_and(crate::app::worktree_picker::WorktreeList::has_settled)
            });
            type_keys(app, "q");
        }
    });
    drop(silent);
}

/// A silent disk holds as many threads as one folder may have, and the
/// worktrees of another repository are dated all the same.
#[test]
fn a_silent_disk_holds_back_no_other_repository() {
    let (here, there) = (Trees::new(), Trees::new());
    let silent: Vec<Silent> = (0..20)
        .map(|i| {
            let name = format!("t{i:02}");
            here.add(&name, 7_200, 7_200);
            here.silence(&name, 7_200)
        })
        .collect();
    there.add("healthy", 7_200, 7_200);
    here.driven(|app| {
        let first = app.state.active;
        app.ready_test_project(first, &here.repo);
        let second = app.add_test_project(&there.repo);
        open_list(app);
        let mut held: Vec<Option<std::fs::File>> = silent.iter().map(|_| None).collect();
        land(app, "every thread of the first to be held", |_| {
            for (tree, held) in silent.iter().zip(&mut held) {
                *held = held.take().or_else(|| tree.reached());
            }
            held.iter().flatten().count() == crate::git::dating::BESIDE
        });
        app.switch_project(second);
        open_list(app);
        land(app, "the other repository's times", |app| {
            rows(app).iter().all(|row| is_dated(row))
        });
        assert_eq!(branches(&rows(app)), ["main", "healthy"]);
    });
}

/// After a key no row moves and no number changes, though the times go on
/// landing: a number typed goes to the row that showed it.
#[test]
fn after_a_key_no_row_moves_and_a_number_goes_to_the_row_that_showed_it() {
    let trees = Trees::new();
    trees.add("by-its-records", 7_200, 90_000);
    trees.add("by-its-files", 90_000, 3_700);
    let silent = trees.silence("by-its-files", 3_700);
    trees.driven(|app| {
        open_list(app);
        let held = silent.until_reached();
        let before = rows(app);
        assert!(before[1].contains("[2]") && before[1].contains("by-its-records"));
        type_keys(app, "2");
        silent.answer(held);
        land(app, "the last time", |app| {
            is_dated(&row_of(app, "by-its-files"))
        });
        let after = rows(app);
        assert_eq!(branches(&after), branches(&before));
        for (was, is) in before.iter().zip(&after) {
            let path = |row: &str| row[..row.find(['/', '~']).unwrap()].chars().count();
            assert_eq!(path(was), path(is), "a column moved: {was:?}, {is:?}");
        }
        type_keys(app, "\n");
        assert_eq!(app.state.cur().listing.dir, trees.path("by-its-records"));
    });
}

/// `q` closes the list for good: a time that lands since opens nothing, and
/// the next `W l` dates every tree, the one still held included.
#[test]
fn a_list_closed_stays_closed_and_the_next_is_dated_whole() {
    let trees = Trees::new();
    trees.add("a", 7_200, 7_200);
    let silent = trees.silence("a", 7_200);
    trees.driven(|app| {
        open_list(app);
        let held = silent.until_reached();
        type_keys(app, "q");
        assert!(rows(app).is_empty(), "q left it open");
        app.apply_worktree_rows();
        assert!(rows(app).is_empty(), "a time that landed opened it again");
        open_list(app);
        silent.answer(held);
        land(app, "every time", |app| {
            rows(app).iter().all(|r| is_dated(r))
        });
    });
}

/// A tree removed with the list open has no time, and one made since isn't
/// listed until the next `W l`; picking the removed one says it is gone.
#[test]
fn a_tree_removed_meanwhile_has_no_time_and_moves_nothing() {
    let trees = Trees::new();
    trees.add("a", 7_200, 7_200);
    trees.add("b", 10_800, 10_800);
    let silent = trees.silence("a", 7_200);
    trees.driven(|app| {
        open_list(app);
        let held = silent.until_reached();
        std::fs::remove_dir_all(trees.path("b")).unwrap();
        trees.add("c", 60, 60);
        silent.answer(held);
        land(app, "the times", |app| is_dated(&row_of(app, "a")));
        assert_eq!(branches(&rows(app)), ["main", "a", "b"]);
        type_keys(app, "3\n");
        assert_eq!(app.state.cur().listing.dir, trees.repo, "no folder to open");
        assert!(app.flash_text().is_some(), "and nothing is said");
        open_list(app);
        assert!(branches(&rows(app)).contains(&"c"));
    });
}

/// Each project's list keeps its own rows: one opened in another project
/// meanwhile takes nothing from it, and its times land while it's out of view.
#[test]
fn a_list_in_another_project_keeps_its_own_rows() {
    let (here, there) = (Trees::new(), Trees::new());
    here.add("here", 7_200, 7_200);
    there.add("there", 7_200, 7_200);
    let silent = here.silence("here", 7_200);
    here.driven(|app| {
        let first = app.state.active;
        app.ready_test_project(first, &here.repo);
        let second = app.add_test_project(&there.repo);
        open_list(app);
        let held = silent.until_reached();
        app.switch_project(second);
        open_list(app);
        land(app, "the other project's times", |app| {
            rows(app).iter().all(|row| is_dated(row))
        });
        silent.answer(held);
        land(app, "the first list's times, out of view", |app| {
            rows_in(app, first).iter().all(|row| is_dated(row))
        });
        assert_eq!(branches(&rows(app)), ["main", "there"]);
        app.switch_project(first);
        assert_eq!(branches(&rows(app)), ["main", "here"]);
        type_keys(app, "2\n");
        assert_eq!(app.state.cur().listing.dir, here.path("here"));
    });
}

/// With no thread to be had to walk the trees, the list opens all the same,
/// and says that no time is known and why.
#[test]
fn with_no_thread_to_be_had_the_list_opens_undated() {
    let trees = Trees::new();
    trees.add("a", 7_200, 7_200);
    trees.driven(|app| {
        app.worktree_list();
        let landed = &mut app.runtime.pickers.worktree_rows.results;
        assert!(landed.wait(Duration::from_secs(5)));
        crate::app::landing::tests::with_no_threads(|| app.apply_worktree_rows());
        assert!(row_of(app, "a").contains(" ? "), "{:#?}", rows(app));
        let flash = app.flash_text().unwrap_or_default().to_owned();
        assert!(flash.contains("no thread"), "{flash:?}");
        type_keys(app, "2\n");
        assert_eq!(app.state.cur().listing.dir, trees.path("a"));
    });
}
