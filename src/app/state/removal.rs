//! The question `R` and `dd` ask before a delete. It names how many files go,
//! what is inside a folder included, and only the disk says how many that is.
//! So it opens at once with what the listing knows, and a worker counts
//! (`GraveyardOp::Count`): until its answer lands the question says that a
//! folder's files are being counted.
//!
//! `y` deletes the paths the question was asked about, counted or not
//! (`pending_delete_preview`), and those are the paths counted. An answer
//! that lands after its question has closed, or under a newer one, changes
//! nothing. It deletes each only while that is what the list showed as it asked
//! (`Folders::asked_to_remove`), which the worker looks at. A count stops as its
//! question closes (`graveyard_ops::counts`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{AppState, ApplyResult, Commander};
use crate::app::graveyard_ops::GraveyardOp;
use crate::app::{Effect, Mode, Prompt, PromptKind, View};
use crate::fs::EntryKind;
use crate::words::{counted, plural};

/// Upper bound on the files counted inside the folders asked about. The count
/// says how much a delete takes, so past an "obviously huge" tree the exact
/// number stops mattering: at the cap the question shows `N+`.
const COUNT_CAP: u64 = 50_000;

/// What the question says in place of a number of files: until the count lands,
/// and if there is to be none.
const COUNTING: [&str; 2] = ["counting its files…", "counting their files…"];
const NOT_COUNTED: [&str; 2] = ["its files not counted", "their files not counted"];

/// What a delete takes: the files and folders asked about, and the files
/// `inside` those folders, `None` while they are being counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Removal {
    files: u64,
    dirs: u64,
    inside: Option<u64>,
}

impl Removal {
    /// Count what removing `paths` takes; `None` once `stop` is set, which is
    /// looked at before each file. Walks the disk, so off spyc's first thread.
    pub fn count(paths: &[PathBuf], stop: &AtomicBool) -> Option<Self> {
        let (mut files, mut dirs, mut inside) = (0, 0, 0);
        for path in paths {
            crate::reads_here::reading();
            #[cfg(test)]
            held::pass(path);
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            match std::fs::symlink_metadata(path) {
                Ok(found) if found.is_dir() => {
                    dirs += 1;
                    inside += count_files_in_dir_capped(path, COUNT_CAP - inside, stop)?;
                }
                _ => files += 1,
            }
        }
        Some(Self {
            files,
            dirs,
            inside: Some(inside),
        })
    }

    fn question(self) -> String {
        let Self { files, dirs, .. } = self;
        let it = plural(dirs, "it", "them");
        let inside = match self.inside {
            None => {
                let [one, many] = COUNTING;
                format!("all in {it} ({})", plural(dirs, one, many))
            }
            Some(COUNT_CAP..) => format!("{COUNT_CAP}+ files in {it}"),
            Some(n) => format!("{} in {it}", counted(n, "file")),
        };
        // "12 files" are "the 12 files" of the folders named before them.
        let the = if self.inside.is_some() { "the " } else { "" };
        let what = match (files, dirs) {
            (_, 0) => counted(files, "file"),
            (0, 1) => format!("this folder and {the}{inside}"),
            (0, _) => format!("{dirs} folders and {the}{inside}"),
            _ => format!(
                "{}, and {} with {inside}",
                counted(files, "file"),
                counted(dirs, "folder")
            ),
        };
        format!("remove {what}? [y/N] ")
    }
}

impl AppState {
    /// `R`, `dd` and `Ndd`: ask before removing the selection, or for a
    /// `count` the cursor's row and those below it, which leaves picks out.
    pub(super) fn ask_to_remove(&mut self, count: Option<usize>) -> ApplyResult {
        let paths = self.removal_of(count);
        if paths.is_empty() {
            return ApplyResult::Handled;
        }
        // An archive's members are on no disk to count.
        let on_disk = !paths.iter().all(|path| self.mounts.holds_member(path));
        let dirs = if on_disk {
            self.dirs_listed(&paths, count)
        } else {
            0
        };
        let known = Removal {
            files: paths.len() as u64 - dirs,
            dirs,
            inside: None,
        };
        self.folders.asked_to_remove = self.seen_at(paths.iter().map(PathBuf::as_path));
        self.mode = Mode::Prompting(Prompt::simple(PromptKind::RemoveConfirm, known.question()));
        let paths = Arc::new(paths);
        self.pending_delete_preview = Some(paths.to_vec());
        self.removals_asked += 1;
        if !on_disk {
            return ApplyResult::Handled;
        }
        let ask = self.removals_asked;
        ApplyResult::Post(vec![Effect::Graveyard(GraveyardOp::Count { ask, paths })])
    }

    /// How many of `paths`, asked about with `count`, the column lists as
    /// folders. A filter can hide a pick from the rows but not the listing.
    fn dirs_listed(&self, paths: &[PathBuf], count: Option<usize>) -> u64 {
        if let (None, Some(asked)) = (count, self.asked_selection()) {
            return asked.iter().filter(|one| one.is_dir).count() as u64;
        }
        let col = self.cur();
        let is_dir = |kind: EntryKind| kind == EntryKind::Dir;
        let dirs = if count.is_none() && col.view == View::Dir && !col.picks.is_empty() {
            let listed = col.listing.entries.iter();
            listed
                .filter(|e| is_dir(e.kind) && col.picks.contains(&e.path))
                .count()
        } else {
            let rows = col.rows.iter().skip(col.cursor.index).take(paths.len());
            rows.filter(|r| is_dir(r.kind)).count()
        };
        dirs as u64
    }

    /// The disks that `paths`, which the question up asks about, are on, as
    /// their column's listing has them: `None` stands for those it doesn't
    /// say.
    pub fn disks_of(&self, paths: &[PathBuf]) -> Vec<Option<u64>> {
        let asked: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let listed = self.col(self.side_of_question()).listing.entries.iter();
        let mut found = 0;
        let mut disks = HashSet::new();
        for entry in listed.filter(|entry| asked.contains(entry.path.as_path())) {
            found += 1;
            disks.insert(entry.disk);
        }
        if found < asked.len() {
            disks.insert(None);
        }
        disks.into_iter().collect()
    }

    /// The question before a delete that is up, as `removals_asked` numbered it.
    pub fn removal_up(&self) -> Option<u64> {
        let asks =
            matches!(&self.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::RemoveConfirm));
        asks.then_some(self.removals_asked)
    }

    /// The rows of `column` it would take, none when no such question is up,
    /// another having replaced it included. An inventory's or a graveyard's
    /// entry stays when the file it came from goes, so it is one only in the
    /// column that asks. The rows drawn are built anew as
    /// [`Self::removal_up`] changes.
    pub fn rows_to_delete(&self, column: &Commander) -> &[PathBuf] {
        let asks = self.col(self.side_of_question());
        if column.view != View::Dir && !std::ptr::eq(column, asks) {
            return &[];
        }
        let asked = self.pending_delete_preview.as_deref();
        let up = self.removal_up().and(asked);
        up.unwrap_or_default()
    }

    /// The count the `ask`th question asked for has landed: say it, if that
    /// question is still up. Whether what it says changed.
    pub fn show_removal(&mut self, ask: u64, counted: Removal) -> bool {
        self.reword_removal(ask, |_| counted.question())
    }

    /// The `ask`th question's files won't be counted: say so, as
    /// [`Self::show_removal`] says a count.
    pub fn show_uncounted(&mut self, ask: u64) -> bool {
        self.reword_removal(ask, |asked| {
            let asked = asked.replace(COUNTING[0], NOT_COUNTED[0]);
            asked.replace(COUNTING[1], NOT_COUNTED[1])
        })
    }

    fn reword_removal(&mut self, ask: u64, reworded: impl FnOnce(&str) -> String) -> bool {
        let Mode::Prompting(prompt) = &mut self.mode else {
            return false;
        };
        if !matches!(prompt.kind, PromptKind::RemoveConfirm) || ask != self.removals_asked {
            return false;
        }
        let question = reworded(&prompt.prefix);
        let changed = prompt.prefix != question;
        prompt.prefix = question;
        changed
    }
}

/// Count regular-file entries inside `dir`, **stopping once `cap` is reached**,
/// so a value of `cap` means "at least `cap`". Symlinks count as a single entry
/// (not followed) to match what `remove_tree` will actually unlink. Iterative,
/// so a deep tree can't blow the stack. `None` once `stop` is set.
fn count_files_in_dir_capped(dir: &Path, cap: u64, stop: &AtomicBool) -> Option<u64> {
    let mut n = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if n >= cap {
            break;
        }
        crate::reads_here::reading();
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for ent in rd.flatten() {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let Ok(md) = std::fs::symlink_metadata(ent.path()) else {
                continue;
            };
            if md.file_type().is_symlink() || md.is_file() {
                n += 1;
                if n >= cap {
                    return Some(n);
                }
            } else if md.is_dir() {
                stack.push(ent.path());
            }
        }
    }
    Some(n)
}

/// Files and folders whose count waits until a test lets it go, as it does on
/// a disk that doesn't answer.
#[cfg(test)]
pub mod held {
    use std::path::{Path, PathBuf};
    use std::sync::{Condvar, Mutex};

    static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static LET_GO: Condvar = Condvar::new();

    #[must_use = "the counts go on once it drops"]
    pub struct Held(PathBuf);

    /// Hold each count of `path` from now on, until what this returns drops.
    pub fn hold(path: &Path) -> Held {
        HELD.lock().unwrap().push(path.to_path_buf());
        Held(path.to_path_buf())
    }

    impl Drop for Held {
        fn drop(&mut self) {
            HELD.lock().unwrap().retain(|path| *path != self.0);
            LET_GO.notify_all();
        }
    }

    pub(super) fn pass(path: &Path) {
        let held = HELD.lock().unwrap();
        drop(LET_GO.wait_while(held, |held| held.iter().any(|h| h == path)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counted(paths: &[PathBuf]) -> Removal {
        Removal::count(paths, &AtomicBool::new(false)).expect("nothing stops it")
    }

    fn within(dir: &Path, cap: u64) -> u64 {
        count_files_in_dir_capped(dir, cap, &AtomicBool::new(false)).expect("nothing stops it")
    }

    /// The count of a folder that has been told to stop looks no further into
    /// it.
    #[test]
    fn a_count_told_to_stop_stops_inside_a_folder() {
        asked(|_, dir, _, _| {
            let stopped = AtomicBool::new(true);
            assert_eq!(count_files_in_dir_capped(dir, 100, &stopped), None);
        });
    }

    /// `R` on a folder of three files, one of them in a folder below it.
    fn asked(body: impl FnOnce(&mut AppState, &Path, u64, Vec<PathBuf>)) {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let dir = root.join("here");
        std::fs::create_dir_all(dir.join("deep/er")).unwrap();
        for file in ["deep/a", "deep/b", "deep/er/c", "z"] {
            std::fs::write(dir.join(file), "x").unwrap();
        }
        crate::state::with_state_root(&root.join("state"), || {
            let mut state = AppState::test_default(dir.clone());
            state.refresh_listing();
            let (ask, paths) = ask(&mut state, None);
            body(&mut state, &dir, ask, paths);
        });
    }

    fn ask(state: &mut AppState, count: Option<usize>) -> (u64, Vec<PathBuf>) {
        let ApplyResult::Post(effects) = state.ask_to_remove(count) else {
            panic!("nothing counts it");
        };
        match effects.into_iter().next() {
            Some(Effect::Graveyard(GraveyardOp::Count { ask, paths })) => (ask, paths.to_vec()),
            other => panic!("{other:?}"),
        }
    }

    fn question(state: &AppState) -> &str {
        match &state.mode {
            Mode::Prompting(prompt) => &prompt.prefix,
            Mode::Normal => "",
        }
    }

    #[test]
    fn the_question_says_it_counts_until_the_count_lands() {
        asked(|state, _, ask, paths| {
            assert_eq!(
                question(state),
                "remove this folder and all in it (counting its files…)? [y/N] "
            );
            assert_eq!(state.pending_delete_preview.as_ref(), Some(&paths));
            assert!(state.show_removal(ask, counted(&paths)));
            assert_eq!(
                question(state),
                "remove this folder and the 3 files in it? [y/N] "
            );
        });
    }

    /// `1dd`, whose count is slow, then `2dd`: the first count is of other
    /// files than `y` would delete now.
    #[test]
    fn a_count_that_lands_under_a_newer_question_changes_nothing() {
        asked(|state, dir, first, deep| {
            state.mode = Mode::Normal;
            let (second, both) = ask(state, Some(2));
            assert_eq!(both, [dir.join("deep"), dir.join("z")]);
            let before = question(state).to_owned();
            assert!(!state.show_removal(first, counted(&deep)));
            assert_eq!(question(state), before, "another question's count");
            assert!(state.show_removal(second, counted(&both)));
            assert_eq!(
                question(state),
                "remove 1 file, and 1 folder with 3 files in it? [y/N] "
            );
        });
    }

    #[test]
    fn a_count_that_lands_after_its_question_closed_changes_nothing() {
        asked(|state, _, ask, paths| {
            state.mode = Mode::Normal;
            assert!(!state.show_removal(ask, counted(&paths)));
            assert_eq!(question(state), "");
            state.mode = Mode::Prompting(Prompt::simple(PromptKind::QuitConfirm, "quit? "));
            assert!(!state.show_removal(ask, counted(&paths)));
            assert_eq!(question(state), "quit? ", "another prompt's text");
        });
    }

    /// The listing may be behind the disk: a file it lists that is a folder by
    /// now is counted as one.
    #[test]
    fn a_count_corrects_what_the_listing_said() {
        asked(|state, dir, _, _| {
            state.mode = Mode::Normal;
            state.cur_mut().cursor.index = 1;
            let (ask, paths) = ask(state, None);
            assert_eq!(question(state), "remove 1 file? [y/N] ");
            assert!(
                !state.show_removal(ask, counted(&paths)),
                "nothing to draw again"
            );
            std::fs::remove_file(dir.join("z")).unwrap();
            std::fs::create_dir(dir.join("z")).unwrap();
            assert!(state.show_removal(ask, counted(&paths)));
            assert_eq!(
                question(state),
                "remove this folder and the 0 files in it? [y/N] "
            );
        });
    }

    #[test]
    fn a_question_whose_files_go_uncounted_says_so() {
        asked(|state, _, ask, _| {
            assert!(!state.show_uncounted(ask + 1), "another question's");
            assert!(state.show_uncounted(ask));
            assert_eq!(
                question(state),
                "remove this folder and all in it (its files not counted)? [y/N] "
            );
        });
    }

    #[test]
    fn a_huge_tree_is_counted_to_the_cap() {
        let huge = Removal {
            files: 0,
            dirs: 2,
            inside: Some(COUNT_CAP),
        };
        assert_eq!(
            huge.question(),
            "remove 2 folders and the 50000+ files in them? [y/N] "
        );
    }

    #[test]
    fn count_files_capped_counts_under_cap_and_stops_at_cap() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        // 3 files at top + 2 in a subdir = 5 regular files (the dir itself
        // is not counted, matching what `remove_tree` unlinks).
        for i in 0..3 {
            fs::write(root.join(format!("f{i}")), "x").unwrap();
        }
        let sub = root.join("sub");
        fs::create_dir(&sub).unwrap();
        for i in 0..2 {
            fs::write(sub.join(format!("g{i}")), "x").unwrap();
        }

        // Under the cap → exact recursive count.
        assert_eq!(within(root, 100), 5);
        // Cap reached → walk stops; a return == cap means "at least cap"
        // (the prompt then shows `N+`).
        assert_eq!(within(root, 3), 3);
        // A zero cap walks nothing.
        assert_eq!(within(root, 0), 0);
    }
}
