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
    use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, utimensat};
    let now = crate::sysinfo::epoch_secs();
    let at = Timespec {
        tv_sec: i64::try_from(now - secs).unwrap(),
        tv_nsec: 0,
    };
    let times = Timestamps {
        last_access: at,
        last_modification: at,
    };
    utimensat(CWD, path, &times, AtFlags::SYMLINK_NOFOLLOW).unwrap();
}

/// A repository and its linked worktrees, each on the branch of its name.
struct Trees {
    base: PathBuf,
    repo: PathBuf,
    /// Dropped last, once each held walk has been let go.
    _tmp: tempfile::TempDir,
}

/// A `.gitignore` no read of which ends before the test lets it go.
struct Silent {
    fifo: PathBuf,
    /// How many seconds old the tree's newest file is.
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
    fn until_reached(&self) -> std::fs::File {
        let mut held = None;
        crate::patience::until(
            "a walk to come to the silent tree",
            Duration::from_millis(5),
            || {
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
        aged(&plain, self.files);
        std::fs::rename(&plain, &self.fifo).unwrap();
        aged(tree, self.files);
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
    fn new() -> Self {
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

    fn path(&self, name: &str) -> PathBuf {
        self.base.join("trees").join(name)
    }

    /// A worktree `name` whose git records were written `records` seconds ago
    /// and whose newest file `files` seconds ago.
    fn add(&self, name: &str, records: u64, files: u64) {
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
    fn silence(&self, name: &str, files: u64) -> Silent {
        let fifo = self.path(name).join(".gitignore");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap();
        assert!(made.success());
        aged(&fifo, files);
        aged(&self.path(name), files);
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
fn rows(app: &App) -> Vec<String> {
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
fn branches(rows: &[String]) -> Vec<&str> {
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

fn is_dated(row: &str) -> bool {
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

/// Untouched, the list settles into the order of its times once they are in,
/// with the cursor on the tree it was on.
#[test]
fn an_untouched_list_settles_and_its_cursor_stays_on_its_tree() {
    let trees = Trees::new();
    trees.add("by-its-records", 7_200, 90_000);
    trees.add("by-its-files", 90_000, 3_700);
    let silent = trees.silence("by-its-files", 3_700);
    trees.driven(|app| {
        app.state
            .chdir_side(state::Side::Left, &trees.path("by-its-records"))
            .unwrap();
        open_list(app);
        let held = silent.until_reached();
        assert_eq!(
            branches(&rows(app)),
            ["main", "by-its-records", "by-its-files"],
            "the order the records give"
        );
        assert!(cursor_row(app).contains("← current"));
        silent.answer(held);
        land(app, "the true order", |app| {
            branches(&rows(app)) == ["main", "by-its-files", "by-its-records"]
        });
        assert!(cursor_row(app).contains("← current"), "{}", cursor_row(app));
        assert!(rows(app)[2].contains("[3]"), "{:#?}", rows(app));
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
        let landed = &mut app.runtime.worktree_rows.results;
        assert!(landed.wait(Duration::from_secs(5)));
        crate::app::landing::tests::with_no_threads(|| app.apply_worktree_rows());
        assert!(row_of(app, "a").contains(" ? "), "{:#?}", rows(app));
        let flash = app.flash_text().unwrap_or_default().to_owned();
        assert!(flash.contains("no thread"), "{flash:?}");
        type_keys(app, "2\n");
        assert_eq!(app.state.cur().listing.dir, trees.path("a"));
    });
}
