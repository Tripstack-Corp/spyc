//! Git worker-result application (`impl App`), extracted from the event
//! loop so the git result path is decoupled from `mod.rs`. `impl App` in a
//! child module — reads App's private `self.state` via the
//! descendant-module rule, same pattern as `effect` / `actions`.

use std::path::{Path, PathBuf};

use super::git_view_session::{DiffScope, GitViewKind};
use super::{App, Effect, state};

pub(super) mod walks;

/// The git worker's answer to `req`; none to a walk the column no longer waits
/// for, nor to a look that finds the exclude files as they were, so it wakes
/// nothing.
///
/// The walk has the stat-before-AND-after consistency guard
/// (`repo_status_stable`): the cache-key mtimes are re-checked across the walk
/// so the entries are never paired with a mtime they don't correspond to. The
/// "newer key, older status" combination — a stale snapshot stamped with the
/// current index mtime — would make the 1 Hz poll short-circuit forever, hiding
/// committed/staged changes until an unrelated later write moved the mtime (the
/// stale-marker bug this guards against).
pub(super) fn answer(req: state::GitWorkerRequest) -> Option<state::GitWorkerResult> {
    if req.is_superseded() {
        return None;
    }
    // Borrowed: the look is out until the walk it asks for is done too.
    if req.look.as_ref().is_some_and(|look| !look.finds_a_change()) {
        return None;
    }
    // Before the walk, so a file changed during it is found by the next look.
    let excludes = crate::git::excludes::Stamp::of(&req.repo_root);
    let (entries, index_mtime, head_mtime) = crate::git::status::repo_status_stable(&req.repo_root);
    Some(state::GitWorkerResult {
        generation: req.generation,
        repo_root: req.repo_root,
        // Echo the requesting column so the result routes back to it.
        project: req.project,
        side: req.side,
        entries,
        index_mtime,
        head_mtime,
        excludes,
    })
}

impl App {
    /// `g r` — restore the cursor's deleted (struck-through) file from the
    /// index/HEAD back into the worktree. Only acts on a ghost row; the actual
    /// blob read + write runs off-thread via `Effect::FileOp` (no blocking IO
    /// on the input path), and the resulting refresh clears the ghost.
    pub fn git_restore_cursor(&mut self) -> Vec<Effect> {
        let Some(row) = self.state.cur().rows.get(self.state.cur().cursor.index) else {
            return Vec::new();
        };
        if !row.deleted {
            self.state
                .flash_error("g r restores a deleted file; the cursor isn't on one");
            return Vec::new();
        }
        let path = row.path.clone();
        let Some(repo_root) = self.state.cur().git_cache.current_repo_root.clone() else {
            self.state.flash_error("restore: not in a git repository");
            return Vec::new();
        };
        // Repo-relative, forward slashes (matches how git keys paths).
        let Some(rela_path) = repo_relative(&path, &repo_root) else {
            self.state.flash_error("restore: file is outside the repo");
            return Vec::new();
        };
        vec![Effect::FileOp(super::file_ops::FileOp::GitRestore {
            repo_root,
            rela_path,
        })]
    }

    /// Drain the Model's git-request outbox onto the Runtime's worker
    /// channel. The Model records cache-miss requests in
    /// `state.git_cache.pending_git_requests` (it owns no `Sender`); this sends each
    /// over the Runtime-owned `git_worker.requests`. Called once per loop
    /// iteration just before `recv`, and once after the `App::new`
    /// bootstrap request, so a queued request reaches the worker before the
    /// loop next blocks. With no worker wired (the test harness) the outbox
    /// stays empty because `git_worker_available` gates the push, so this is
    /// a no-op; the defensive `clear` only guards the can't-happen case of a
    /// queued request with no sender.
    pub(super) fn flush_git_requests(&mut self) {
        self.start_git_looks();
        let Some(tx) = self.runtime.git_worker.requests.as_ref() else {
            // No worker (test harness): the outboxes stay empty
            // (`git_worker_available` gates the push), so just defensively clear.
            for c in self.state.columns_mut() {
                c.git_cache.pending_git_requests.clear();
            }
            return;
        };
        // Both columns share the one worker channel; each request carries its
        // `side` so the result routes back to the right column.
        for c in self.state.columns_mut() {
            for req in c.git_cache.pending_git_requests.drain(..) {
                let _ = tx.send(req);
            }
        }
    }

    /// Apply a git worker result to domain state, returning whether the
    /// displayed git info/files changed (so the loop can redraw). Honours
    /// the generation + repo-root drop gates.
    pub(super) fn apply_git_worker_result(&mut self, result: state::GitWorkerResult) -> bool {
        // Only the active project is polled, so a walk for another one is
        // stale by the time it could be shown.
        if result.project != self.state.active {
            return false;
        }
        // Route to the column that requested this (the worker echoed its side).
        let side = result.side;
        // Generation gate (per-column): that column navigated past this request.
        if result.generation != self.state.col(side).git_cache.git_generation {
            return false;
        }
        // Relevance gate: even at the same generation, the result is for a
        // specific repo. If the column's repo root no longer matches, discard.
        if self.state.col(side).git_cache.current_repo_root.as_deref()
            != Some(result.repo_root.as_path())
        {
            return false;
        }
        self.state.col_mut(side).git_cache.excludes = result.excludes;
        let Some(entries) = result.entries else {
            // The status walk failed (not in a repo by the time the
            // worker ran, etc.). Leave existing state.
            return false;
        };
        let (Some(index_mtime), Some(head_mtime)) = (result.index_mtime, result.head_mtime) else {
            return false;
        };
        // An empty `=git` list says so only once a walk landed, whatever it found.
        let first = self.state.col(side).git_cache.git_status_cache.is_none();
        let first_answer = first && self.state.col(side).rows.is_empty();
        self.state.col_mut(side).git_cache.git_status_cache = Some(state::GitStatusCache {
            repo_root: result.repo_root.clone(),
            index_mtime,
            head_mtime,
            entries,
        });
        // Seed the 1 Hz poll cache too — without this the next safety
        // poll would observe a None cache and re-fire the status walk.
        self.state.col_mut(side).git_cache.git_poll_cache = Some((index_mtime, head_mtime));
        // Re-filter against that column's listing dir prefix and refresh its
        // display string, whose `*` comes from the cache just stored.
        let listing_dir = self.state.col(side).listing.dir.clone();
        let new_files = {
            let cache = self
                .state
                .col(side)
                .git_cache
                .git_status_cache
                .as_ref()
                .expect("git_status_cache set just above");
            let prefix = listing_dir
                .strip_prefix(&cache.repo_root)
                .unwrap_or(std::path::Path::new(""))
                .to_string_lossy()
                .into_owned();
            crate::git::status::map_to_listing(&cache.entries, &prefix)
        };
        let new_info = self.state.shown_branch(side);
        let changed = new_files != self.state.col(side).git.files
            || new_info != self.state.col(side).git.info;
        self.state.col_mut(side).git.set(new_info, new_files);
        // This walk reflects the post-unlink working tree, so the optimistic
        // `R` ghosts have done their job: a tracked deletion is now a real
        // `is_deleted()` ghost in `git.files`, and an untracked/ignored removal
        // is simply gone. Clear them — forcing a rebuild even when git markers
        // were otherwise unchanged, so an optimistic ghost for an untracked file
        // (which git won't report) doesn't linger.
        let had_pending = !self.state.col(side).pending_ghosts.is_empty();
        if had_pending {
            self.state.col_mut(side).pending_ghosts.clear();
        }
        if changed || had_pending {
            // This result is for `side`, which is not necessarily the focused
            // column — rebuild the one that actually changed.
            self.state.rebuild_rows_keeping_cursor_for(side);
        }
        // The rows this walk lists are the ones a restored cursor waited for.
        self.state.col_mut(side).restored_cursor = None;
        changed || had_pending || first_answer
    }

    /// `git show <sha>` into the pager. Uppercase action for a
    /// matched git SHA — the value of the picker for a
    /// commit-discussion workflow. Builds the structured model off-thread (gix)
    /// and renders it in-house via the git-view session.
    pub fn open_git_show_pager(&mut self, sha: &str) {
        let Some(root) = self.state.cur().git_cache.current_repo_root.clone() else {
            self.state.flash_error("git show: not in a git repository");
            return;
        };
        self.open_git_view(
            GitViewKind::Show {
                repo_root: root,
                rev: sha.to_string(),
            },
            format!("git show {sha}"),
        );
    }

    /// `gd`, `gD`, `gu` and `gm`: the selection's diff at the key's scope, in
    /// a repository.
    pub(super) fn git_diff_action(&mut self, action: &crate::keymap::Action) {
        use crate::keymap::Action;
        if self.state.cur().git.info.is_none() {
            self.state.flash_error("not in a git repository");
            return;
        }
        match action {
            Action::GitDiffBranch => self.open_branch_diff(),
            Action::GitDiffWholeBranch => self.open_whole_branch_diff(None),
            Action::GitDiffCached => self.open_git_diff(DiffScope::Cached),
            Action::GitDiffUnstaged => self.open_git_diff(DiffScope::IndexToWorktree),
            _ => self.open_git_diff(DiffScope::HeadToWorktree),
        }
    }

    /// g d / g D / g u — run `git diff` on selection and show in pager.
    ///
    /// `gd` ([`DiffScope::HeadToWorktree`]) shows diff-vs-HEAD (staged +
    /// unstaged + new) so it matches the `~` marker semantics — `~` flags
    /// anything different from HEAD. `gD` ([`DiffScope::Cached`], `--cached`)
    /// keeps the staged-only "what would commit" view. `gu`
    /// ([`DiffScope::IndexToWorktree`], plain `git diff`) shows only the
    /// unstaged delta — "what changed since you staged". The structured model
    /// is built off-thread (gix) and rendered in-house; the gix diff surfaces
    /// untracked files too.
    pub fn open_git_diff(&mut self, scope: DiffScope) {
        let Some((root, rel)) = self.selection_in_repo() else {
            return;
        };
        let title = match scope {
            DiffScope::Cached => "git diff --cached",
            DiffScope::IndexToWorktree => "git diff (unstaged)",
            DiffScope::HeadToWorktree => "git diff HEAD (+ new)",
        };
        self.open_git_view(
            GitViewKind::Diff {
                repo_root: root,
                paths: rel,
                scope,
            },
            title.to_string(),
        );
    }

    /// `gm` — the selection's changes since the branch left the repo's
    /// default base, chosen as `gd` chooses its paths.
    pub fn open_branch_diff(&mut self) {
        let Some((repo_root, paths)) = self.selection_in_repo() else {
            return;
        };
        self.open_since_base(repo_root, paths, None);
    }

    /// `:diff [<base>]` — the whole repository's changes since the branch
    /// left `<base>`, or the repo's default base: what this branch changed,
    /// from anywhere in it.
    pub(super) fn cmd_diff(&mut self, base: &str) -> Vec<Effect> {
        if let Some(why) = self
            .state
            .place_refusal(&crate::keymap::Action::GitDiffBranch)
        {
            self.state.flash_error(why);
            return Vec::new();
        }
        self.open_whole_branch_diff((!base.is_empty()).then(|| base.to_string()));
        Vec::new()
    }

    /// `gM`, and `:diff`'s body: the whole repository's changes since the
    /// branch left `base`, or the repo's default base, wherever the cursor is.
    fn open_whole_branch_diff(&mut self, base: Option<String>) {
        let Some(repo_root) = self.state.asked_repo_root() else {
            self.state.flash_error("git diff: not in a git repository");
            return;
        };
        self.open_since_base(repo_root, Vec::new(), base);
    }

    /// Build the diff since the branch left `base` off-thread. Only the worker
    /// knows the commit it left at, so the worker titles the view.
    fn open_since_base(&mut self, repo_root: PathBuf, paths: Vec<String>, base: Option<String>) {
        self.open_git_view(
            GitViewKind::SinceBase {
                repo_root,
                paths,
                base,
            },
            "git diff".to_string(),
        );
    }

    /// The selection as `gd` reads it: the focused column's repo root and each
    /// selected path relative to it, forward-slashed as the status
    /// path-mapping's `strip_prefix(&repo_root)` does. A path outside the repo
    /// is skipped, since it can't appear in this repo's diff. `None` when
    /// there is nothing to diff, with a flash outside a repository.
    fn selection_in_repo(&mut self) -> Option<(PathBuf, Vec<String>)> {
        let paths = self.state.selection_paths();
        if paths.is_empty() {
            return None;
        }
        let Some(root) = self.state.asked_repo_root() else {
            self.state.flash_error("git diff: not in a git repository");
            return None;
        };
        let rel = paths
            .iter()
            .filter_map(|p| repo_relative(p, &root))
            .collect();
        Some((root, rel))
    }

    /// g b — `git blame` on the cursor file. Selection is ignored
    /// (blame on multiple files / a directory is meaningless). Builds the blame
    /// model off-thread (gix) and renders it in-house.
    pub fn open_git_blame(&mut self) {
        let Some(row) = self.state.cur().rows.get(self.state.cur().cursor.index) else {
            self.state.flash_error("git blame: no cursor file");
            return;
        };
        let path = row.path.clone();
        if row.kind == crate::fs::EntryKind::Dir {
            self.state
                .flash_error("git blame: the cursor is on a folder");
            return;
        }
        let Some(root) = self.state.cur().git_cache.current_repo_root.clone() else {
            self.state.flash_error("git blame: not in a git repository");
            return;
        };
        let Some(rel) = repo_relative(&path, &root) else {
            self.state
                .flash_error("git blame: file is outside the repository");
            return;
        };
        let title = format!("git blame {}", row.display);
        self.open_git_view(
            GitViewKind::Blame {
                repo_root: root,
                path: rel,
            },
            title,
        );
    }
}

/// Relativize an absolute `path` to a repo-relative, forward-slash path under
/// `repo_root` (the gix builders want repo-relative paths). Mirrors the status
/// path-mapping's `strip_prefix(&repo_root)`. Returns `None` when `path` is not
/// under `repo_root` (it can't appear in this repo's diff/blame) or when the
/// path is the repo root itself (empty relative path).
fn repo_relative(path: &Path, repo_root: &Path) -> Option<String> {
    let rel = path.strip_prefix(repo_root).ok()?;
    let s = rel.to_string_lossy();
    if s.is_empty() {
        return None;
    }
    // On the target platform separators are already '/', but normalize
    // defensively so the gix path spec matches regardless of host.
    Some(s.replace(std::path::MAIN_SEPARATOR, "/"))
}

#[cfg(test)]
mod tests {
    use super::repo_relative;
    use std::path::Path;

    #[test]
    fn repo_relative_strips_root_prefix() {
        let root = Path::new("/home/u/proj");
        assert_eq!(
            repo_relative(Path::new("/home/u/proj/src/main.rs"), root).as_deref(),
            Some("src/main.rs")
        );
    }

    #[test]
    fn repo_relative_top_level_file() {
        let root = Path::new("/home/u/proj");
        assert_eq!(
            repo_relative(Path::new("/home/u/proj/README.md"), root).as_deref(),
            Some("README.md")
        );
    }

    #[test]
    fn repo_relative_outside_root_is_none() {
        let root = Path::new("/home/u/proj");
        assert!(repo_relative(Path::new("/home/u/other/x"), root).is_none());
    }

    #[test]
    fn repo_relative_root_itself_is_none() {
        let root = Path::new("/home/u/proj");
        assert!(repo_relative(Path::new("/home/u/proj"), root).is_none());
    }

    #[test]
    fn git_restore_cursor_emits_restore_effect_for_a_ghost() {
        use crate::app::file_ops::FileOp;
        use crate::app::{App, Effect, RowData};
        use crate::fs::EntryKind;
        use std::path::PathBuf;

        let root = PathBuf::from("/repo");
        let mut app = App::test_app(root.clone());
        app.state
            .active_project_mut()
            .left
            .git_cache
            .current_repo_root = Some(root.clone());
        app.state.active_project_mut().left.rows = vec![RowData {
            path: root.join("gone.txt"),
            display: "gone.txt".into(),
            kind: EntryKind::File,
            deleted: true,
            away: false,
            entry_id: None,
        }];
        app.state.active_project_mut().left.cursor.index = 0;

        match app.git_restore_cursor().as_slice() {
            [
                Effect::FileOp(FileOp::GitRestore {
                    repo_root,
                    rela_path,
                }),
            ] => {
                assert_eq!(repo_root, &root);
                assert_eq!(rela_path, "gone.txt");
            }
            _ => panic!("expected a single GitRestore effect"),
        }
    }

    /// #2558: with the worker there, each poll asks it for one look at the
    /// exclude files, and for no other while that one is out. A look answers
    /// only when a file changed, with the walk that shows the change.
    #[test]
    fn a_poll_asks_for_one_look_at_the_exclude_files_at_a_time() {
        use super::answer;
        use crate::app::App;
        use crate::app::state::{GitWorkerRequest, Side};
        use crate::git::test_support::run_git;

        let tmp = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(tmp.path()).expect("canonical");
        let (repo, own) = (base.join("r"), base.join("own-excludes"));
        std::fs::create_dir(&repo).expect("mkdir");
        run_git(&repo, &["init", "-q"]);
        let named = own.to_str().expect("utf-8");
        run_git(&repo, &["config", "core.excludesFile", named]);
        std::fs::write(repo.join("a.txt"), "one\n").expect("write");
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "c1"]);
        std::fs::write(repo.join("scratch.txt"), "x\n").expect("write");

        let mut app = App::test_app(repo.clone());
        app.wire_git_worker();
        app.state.update_repo_root(Side::Left, &repo);
        let polled = |app: &mut App| -> Option<GitWorkerRequest> {
            app.look_at_git();
            let mut asked = std::mem::take(&mut app.state.cur_mut().git_cache.pending_git_requests);
            assert!(asked.len() < 2, "{asked:?}");
            asked.pop()
        };
        let marked = |app: &App| app.state.cur().git.files.contains_key("scratch.txt");

        let walk = polled(&mut app).expect("the first poll asks for a walk");
        assert!(walk.look.is_none(), "{walk:?}");
        app.apply_git_worker_result(answer(walk).expect("a walk answers"));
        assert!(marked(&app), "premise: scratch.txt is new");

        let look = polled(&mut app).expect("a poll asks for a look");
        assert!(look.look.is_some(), "{look:?}");
        for _ in 0..3 {
            assert!(polled(&mut app).is_none(), "a second look while one is out");
        }
        assert!(
            answer(look).is_none(),
            "nothing changed, so nothing is said"
        );

        for (rules, shown) in [(Some("scratch.txt\n"), false), (None, true)] {
            match rules {
                Some(rules) => std::fs::write(&own, rules).expect("write"),
                None => std::fs::remove_file(&own).expect("remove"),
            }
            let look = polled(&mut app).expect("the next look, the last one over");
            let walked = answer(look).expect("a changed file is walked for");
            assert!(app.apply_git_worker_result(walked), "the markers changed");
            assert_eq!(marked(&app), shown, "{rules:?}");
            let look = polled(&mut app).expect("a look at the file as it is now");
            assert!(answer(look).is_none(), "the walk noted the change");
        }
    }

    /// The 1 Hz poll must fall silent once a walk has landed. It compares
    /// `compute_git_mtime_key_fast` against `git_poll_cache`, and
    /// `apply_git_worker_result` is what fills that cache — so the walk's key
    /// (`repo_status_stable`) and the poll's have to be the same function. When
    /// the config fold lived only on the poll side, every repo whose
    /// `.git/config` was newer than its branch ref mismatched on each poll,
    /// dispatched a walk, and the walk re-stamped the mismatching key: a full
    /// repo status walk every second for the life of the session.
    #[test]
    fn a_landed_walk_leaves_the_poll_quiet_when_config_is_newest() {
        use crate::app::App;
        use crate::app::state::{GitWorkerResult, Side};

        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        crate::git::test_support::run_git(dir, &["init"]);
        std::fs::write(dir.join("f.txt"), "v1\n").expect("write");
        crate::git::test_support::run_git(dir, &["add", "f.txt"]);
        crate::git::test_support::run_git(dir, &["commit", "-m", "c1"]);
        // Push the shared config past every other input: a config write (spyc's
        // own merge-driver install is one) moves neither `index` nor `HEAD`.
        std::fs::File::options()
            .write(true)
            .open(dir.join(".git/config"))
            .and_then(|f| {
                f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(30))
            })
            .expect("stamp config");

        let mut app = App::test_app(dir.to_path_buf());
        app.state.active_project_mut().left.listing.dir = dir.to_path_buf();
        app.state.update_repo_root(Side::Left, dir);
        // Read the root back so the result's relevance gate sees the same path
        // resolution the column cached (tempdirs are symlinked on macOS).
        let root = app
            .state
            .active_project()
            .left
            .git_cache
            .current_repo_root
            .clone()
            .expect("repo root resolved");
        // Take the off-thread path, where a walk is a request + a generation bump.
        app.state.git_worker_available = true;

        let (entries, index_mtime, head_mtime) = crate::git::status::repo_status_stable(&root);
        let generation = app.state.active_project().left.git_cache.git_generation;
        app.apply_git_worker_result(GitWorkerResult {
            generation,
            repo_root: root,
            project: app.state.active,
            side: Side::Left,
            entries,
            index_mtime,
            head_mtime,
            excludes: crate::git::excludes::Stamp::default(),
        });

        app.look_at_git();
        assert_eq!(
            app.state.active_project().left.git_cache.git_generation,
            generation,
            "the poll must short-circuit on the key the landed walk stamped — a \
             bumped generation means it dispatched another walk"
        );
    }

    #[test]
    fn git_restore_cursor_is_a_noop_on_a_live_row() {
        use crate::app::{App, RowData};
        use crate::fs::EntryKind;
        use std::path::PathBuf;

        let root = PathBuf::from("/repo");
        let mut app = App::test_app(root.clone());
        app.state
            .active_project_mut()
            .left
            .git_cache
            .current_repo_root = Some(root.clone());
        app.state.active_project_mut().left.rows = vec![RowData {
            path: root.join("real.txt"),
            display: "real.txt".into(),
            kind: EntryKind::File,
            deleted: false,
            away: false,
            entry_id: None,
        }];
        app.state.active_project_mut().left.cursor.index = 0;
        assert!(
            app.git_restore_cursor().is_empty(),
            "a live (non-deleted) row produces no restore effect"
        );
    }

    /// A status walk that lands for the **unfocused** column must repaint THAT
    /// column. `rebuild_rows()` targets `cur()` — wherever the keyboard is — so
    /// with `a` focused, every status change in `b` rebuilt `a` and left `b`
    /// drawing whatever markers its row cache was built with. That is the
    /// split-view staleness: `:why-git` reporting `0 markers` while the screen
    /// still drew `~` on `b`'s rows.
    ///
    /// Asserts the RENDERED rows, not `git.files`: the model half is already
    /// correct, so a `git.files` assertion passes with the bug in place and
    /// proves nothing.
    #[test]
    fn a_status_change_in_the_unfocused_column_repaints_that_column() {
        use crate::app::App;
        use crate::app::state::Side;
        use crate::git::test_support::run_git;
        use crate::ui::list_view::GitFileStatus;
        use ratatui::{Terminal, backend::TestBackend};

        fn draw(app: &mut App) {
            let mut t = Terminal::new(TestBackend::new(160, 40)).expect("test backend");
            t.draw(|f| app.render(f)).expect("draw");
        }
        fn tracked_status(app: &App) -> GitFileStatus {
            app.view
                .project()
                .right_cached_rows
                .iter()
                .find(|r| r.display.starts_with("tracked.txt"))
                .expect("b's rendered rows include tracked.txt")
                .git_status
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let a_dir = tmp.path().join("a");
        let b_dir = tmp.path().join("b");
        // Two independent repos: per-column git is the point — `b` shows its own
        // status, not `a`'s.
        for d in [&a_dir, &b_dir] {
            std::fs::create_dir_all(d).expect("mkdir");
            run_git(d, &["init", "-q"]);
            std::fs::write(d.join("tracked.txt"), "one\n").expect("write");
            run_git(d, &["add", "tracked.txt"]);
            run_git(
                d,
                &[
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "user.name=t",
                    "commit",
                    "-qm",
                    "init",
                ],
            );
        }

        let mut app = App::test_app(a_dir);
        app.open_second_commander_at_background(&b_dir)
            .expect("b opens");
        // Opening points `vsplit.focus` at Right; put the keyboard back on `a`,
        // which is the arrangement that goes stale.
        app.state
            .active_project_mut()
            .vsplit
            .as_mut()
            .expect("vsplit open")
            .focus = Side::Left;
        draw(&mut app);
        assert_eq!(
            tracked_status(&app),
            GitFileStatus::clean(),
            "precondition: b starts clean, so the assertion below is not vacuous"
        );

        // Stage a change in `b` only. `git add` moves `.git/index`, so the poll's
        // mtime key genuinely differs — no test-only poking of the cache needed.
        std::fs::write(b_dir.join("tracked.txt"), "two\n").expect("write");
        run_git(&b_dir, &["add", "tracked.txt"]);

        assert!(
            app.state.refresh_git_state(),
            "the poll must observe b's staged change"
        );
        draw(&mut app);

        assert_ne!(
            tracked_status(&app),
            GitFileStatus::clean(),
            "b's RENDERED rows must carry the marker: a walk for the unfocused \
             column has to repaint that column, not whichever one holds the keyboard"
        );
    }

    /// A walk is routed by project as well as by side (#99): two projects'
    /// columns count generations independently and can share a repository, so
    /// a result whose side, generation and repo root all match the active
    /// column must still be dropped when another project asked for it.
    #[test]
    fn a_walk_for_another_project_never_lands_in_the_active_one() {
        use crate::app::App;
        use crate::app::state::{GitWorkerResult, ProjectId, Side};
        use std::path::PathBuf;
        use std::time::UNIX_EPOCH;

        let tmp = tempfile::tempdir().expect("tempdir");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let repo = PathBuf::from("/repo");
            let left = &mut app.state.active_project_mut().left;
            left.listing.dir.clone_from(&repo);
            left.git_cache.current_repo_root = Some(repo.clone());
            left.git_cache.git_status_cache = None;
            left.git_cache.git_poll_cache = None;
            left.pending_ghosts.insert("gone.txt".to_string());
            let generation = left.git_cache.git_generation;
            let result = |project| GitWorkerResult {
                generation,
                repo_root: repo.clone(),
                project,
                side: Side::Left,
                entries: Some(Vec::new()),
                index_mtime: Some(UNIX_EPOCH),
                head_mtime: Some(UNIX_EPOCH),
                excludes: crate::git::excludes::Stamp::default(),
            };

            assert!(!app.apply_git_worker_result(result(ProjectId::new())));
            let left = &app.state.active_project().left;
            assert!(left.git_cache.git_status_cache.is_none());
            assert!(left.git_cache.git_poll_cache.is_none());
            assert!(
                left.pending_ghosts.contains("gone.txt"),
                "another project's walk cleared this column's ghosts"
            );

            let active = app.state.active;
            assert!(app.apply_git_worker_result(result(active)));
            let left = &app.state.active_project().left;
            assert!(left.git_cache.git_status_cache.is_some());
            assert_eq!(
                left.git_cache.git_poll_cache,
                Some((UNIX_EPOCH, UNIX_EPOCH))
            );
            assert!(left.pending_ghosts.is_empty());
        });
    }
}
