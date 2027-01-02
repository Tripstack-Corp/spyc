//! Path-reference navigation and Enter/Edit activation. `activate`
//! (the `Enter` / `e` action handler) descends dirs / displays / edits
//! the cursored file; `goto_file_navigate` (`gf` / `gF`) resolves a path
//! reference scraped from pane output and shows it in the list; and
//! `jump_to_pane_path` does the same from a pre-extracted path string
//! (Quick Select's Path-open). Every way to a folder is opened by `opening`,
//! off the loop. `jump_to_pane_path` / `goto_file_navigate`
//! are `pub` (called from `quick_select` / `effect`); `activate` is
//! `pub(super)` (called from `actions`, and capped to match the
//! app-private `ActivateIntent` it takes).

use std::path::{Path, PathBuf};

use crate::pane::pathref::picked_names;
use crate::shell;

use super::file_ops::PagerDest;
use super::state::folder::{After, Bases, Seek, Want};
use super::{ActivateIntent, App, Effect, EntryKind, View};

mod answers;
mod failed;
mod far;
mod far_folder;
mod far_shown;
mod far_told;
mod gone;
mod opening;
mod project;
mod reads;
mod relist;
mod second;
mod visits;
pub(super) use answers::{Asked, FolderAnswer};
pub(super) use failed::FailedOpen;
pub(super) use far::{FarPlace, FarSeek, FarWant, Sought};
pub(super) use far_folder::{FarOpen, FarOpened};
pub(super) use far_shown::FarFile;
pub(super) use far_told::{disconnected, shown_on, sizes_there, standing};
pub(super) use reads::ReadOut;
pub(super) use relist::{Relist, Reread};
pub(super) use second::{
    BeforeB, ClosedList, DraftSplit, OpenB, SavedB, USERS_B, WhoseB, draft_split,
};
pub(super) use visits::VisitWrites;

/// The directories a path printed in the pane resolves against, best first:
/// the pane's cwd, then its worktree root, since a tool run from a
/// subdirectory (`cargo` in `src/`) prints paths relative to the root; then
/// the focused column's directory and its worktree root, then PROJECT_HOME.
/// Finding the pane's root `stat`s up the tree, so `J` builds this on its
/// worker.
pub(super) fn path_ref_bases(
    pane_cwd: &Path,
    column_dir: &Path,
    column_root: Option<&Path>,
    project_home: Option<&Path>,
) -> Vec<PathBuf> {
    let pane_root = super::state::find_repo_root(pane_cwd);
    let mut bases: Vec<PathBuf> = Vec::new();
    for base in [
        Some(pane_cwd),
        pane_root.as_deref(),
        Some(column_dir),
        column_root,
        project_home,
    ]
    .into_iter()
    .flatten()
    {
        if !bases.iter().any(|b| b == base) {
            bases.push(base.to_path_buf());
        }
    }
    bases
}

/// The path reference `gf` and `J` act on: the newest one in `lines` that
/// exists under any of `bases` ([`path_ref_bases`]).
pub(super) fn find_path_ref(
    lines: &[String],
    bases: &[PathBuf],
) -> Option<crate::pane::pathref::PathRef> {
    crate::pane::pathref::extract_path_ref_under(lines, bases)
}

/// `Enter`'s request for a folder.
fn folder_to_open(path: PathBuf, focus: Option<PathBuf>, after: After) -> Want {
    let seek = match after {
        After::IfAFile(_) => Seek::OrFile,
        _ => Seek::Folder,
    };
    Want {
        focus,
        after,
        ..Want::new(path, seek, "chdir")
    }
}

impl App {
    /// `J`: go to `target`, a folder or a file in one, as typed.
    pub(super) fn jump_to(&mut self, target: &str) -> Vec<Effect> {
        if target.is_empty() {
            return Vec::new();
        }
        let want = match self.far_jump(target).transpose() {
            Some(want) => want,
            None => self.typed_want(target, Seek::LeadsTo, "jump"),
        };
        self.ask_as_typed(want)
    }

    /// [`Self::jump_to`] for a `jump` binding. The configuration is this
    /// machine's, and so is a whole path in it without a host.
    pub(super) fn jump_to_bound(&mut self, target: &str) -> Vec<Effect> {
        if target.is_empty() {
            return Vec::new();
        }
        let here = || Want::new(self.state.path_here(target), Seek::LeadsTo, "jump");
        let want = self.far_jump(target).map(|far| far.unwrap_or_else(here));
        self.ask_as_typed(want)
    }

    /// Open what a typed path wants, or say why it can't be asked for.
    pub(super) fn ask_as_typed(&mut self, want: Result<Want, String>) -> Vec<Effect> {
        match want {
            Ok(want) => {
                let op = self.ask_for_folder(want);
                op.map(Effect::FileOp).into_iter().collect()
            }
            Err(why) => {
                self.state.flash_error(why);
                Vec::new()
            }
        }
    }

    /// What a path printed in the pane is resolved against.
    fn printed_bases(&self, pane_cwd: PathBuf) -> Bases {
        let col = self.state.cur();
        Bases {
            pane_cwd,
            column_dir: col.local_dir().to_path_buf(),
            column_shows: !col.unread && !col.is_far(),
            column_root: col.git_cache.current_repo_root.clone(),
            home: self.state.active_project().home.clone(),
        }
    }

    /// Show in the list a path picked from the pane (`^a u`, its uppercase
    /// open), `raw` as the pane printed it, with any `?` or `!` after it.
    pub fn jump_to_pane_path(&mut self, raw: &str) {
        let names = picked_names(raw);
        let there = names.iter().copied().map(str::to_owned).collect();
        if self.opens_far(Sought::This(there), After::Stay, "") {
            return;
        }
        let tab_cwd = self.runtime.project().pane_tabs.as_ref().map_or_else(
            || self.state.cur().local_dir().to_path_buf(),
            |t| t.active_info().cwd.clone(),
        );
        let names: Vec<_> = (names.into_iter().map(crate::paths::expand_tilde)).collect();
        let path = names.last().cloned().unwrap_or_default();
        let seek = Seek::Named(names, self.printed_bases(tab_cwd));
        // The reason names the path.
        self.open_from_pane(Want::new(path, seek, ""));
    }

    /// `gf` / `gF`: show in the list the newest path the pane's `lines` name,
    /// and with `open_at_line` (`gF`) open the file at the line given with it.
    /// The executor reads the pane, and a worker looks for the path, since each
    /// one tried is a look at the disk.
    pub fn goto_file_navigate(
        &mut self,
        lines: Vec<String>,
        pane_cwd: PathBuf,
        open_at_line: bool,
    ) {
        let after = After::Printed { open: open_at_line };
        if self.active_far_host().is_some() {
            self.opens_far(Sought::Newest(lines), after, "gf");
            return;
        }
        let seek = Seek::Printed(lines, self.printed_bases(pane_cwd));
        self.open_from_pane(Want {
            after,
            ..Want::new(PathBuf::new(), seek, "gf")
        });
    }

    pub(super) fn activate(&mut self, intent: ActivateIntent) -> Vec<Effect> {
        let Some(row) = self.state.cur().rows.get(self.state.cur().cursor.index) else {
            return Vec::new();
        };
        let path = row.path.clone();
        let kind = row.kind;
        let deleted = row.deleted;

        // A git-deleted "ghost" row points at a file that's gone from disk —
        // there's nothing to open or descend into. Surface the deletion instead
        // (and `gd` still shows what was removed).
        if deleted {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            self.state
                .flash_info(format!("{name}: deleted; `gd` shows it, `gr` restores it"));
            return Vec::new();
        }

        // Inventory view: enter drills down to the containing directory and
        // focuses on the item, then continues with the intent on that item.
        if self.state.cur().view == View::Inventory {
            let is_dir = kind == EntryKind::Dir;
            let folder = match path.parent() {
                Some(parent) if !is_dir => parent.to_path_buf(),
                _ => path.clone(),
            };
            let after = if is_dir {
                After::Stay
            } else {
                After::OpenEntry(path.clone(), intent)
            };
            let want = folder_to_open(folder, Some(path.clone()), after);
            return match self.ask_for_folder(want) {
                Some(op) => vec![Effect::FileOp(op)],
                None if is_dir => Vec::new(),
                None => self.activate_file(&path, intent),
            };
        }

        // A folder on another host answers for its links itself.
        if self.is_far(self.state.focused_side()) && kind != EntryKind::Dir {
            let op = self.ask_for_folder(Self::far_entry(path));
            return op.map(Effect::FileOp).into_iter().collect();
        }

        // Symlinks are classified by lstat (`DirEntry::metadata`),
        // so a symlink-to-dir comes through as `Symlink`, not `Dir`. The
        // worker follows it, so Enter does the obvious thing on
        // `node_modules/foo -> .pnpm/...`. We *don't* generalize this to
        // every op — `R`, picks, etc. intentionally operate on the link
        // itself. One in a mounted archive is a member like any other.
        let after = match kind {
            EntryKind::Dir => After::Stay,
            EntryKind::Symlink if !self.state.mounts.holds_member(&path) => After::IfAFile(intent),
            _ => return self.activate_file(&path, intent),
        };
        self.ask_for_folder(folder_to_open(path, None, after))
            .map(Effect::FileOp)
            .into_iter()
            .collect()
    }

    /// Open the file `path`: page it or edit it, as `intent` says, or walk into
    /// it when it is an archive.
    fn activate_file(&mut self, path: &Path, intent: ActivateIntent) -> Vec<Effect> {
        // A member of a mounted archive: its bytes aren't on disk yet, so read
        // it through the mount rather than opening a path that doesn't exist.
        // A *mounted archive* is not a member of itself — it falls through to the
        // container branch below, so leaving one and coming back re-enters it.
        if self.state.mounts.holds_member(path) {
            // A member that is itself a container: walk into it, the same as
            // `Enter` on an archive out on disk. Its bytes have to become a real
            // file first, so the mount rides the extraction.
            if matches!(intent, ActivateIntent::Display)
                && self.state.active_project().config.archive.enable
                && path
                    .file_name()
                    .is_some_and(|n| crate::archive::looks_mountable(&n.to_string_lossy()))
            {
                return self.open_member(
                    path,
                    crate::app::archive_ops::MaterializeThen::Mount {
                        at: path.to_path_buf(),
                        then: None,
                    },
                );
            }
            return match intent {
                ActivateIntent::Display => self.open_member(
                    path,
                    crate::app::archive_ops::MaterializeThen::OpenPager(PagerDest::Overlay {
                        scroll: None,
                    }),
                ),
                // Edit the extracted copy; the next write-back notices the
                // change and puts it back.
                ActivateIntent::Edit => self.open_member(
                    path,
                    crate::app::archive_ops::MaterializeThen::Edit { in_pane: false },
                ),
            };
        }

        // A container: walk into it instead of paging its bytes. The name is only
        // a pre-filter — the worker sniffs the magic and hands back a plain file
        // when the extension lied, so `Enter` still opens `notes.zip` if that's
        // what it really is.
        if self.state.active_project().config.archive.enable
            && path
                .file_name()
                .is_some_and(|n| crate::archive::looks_mountable(&n.to_string_lossy()))
        {
            return self.request_mount(path, false);
        }

        // File: dispatch based on intent.
        match intent {
            ActivateIntent::Display => {
                // An image goes to the full-screen overlay instead of the pager
                // — a hex dump of a PNG answers nothing the picture doesn't.
                let seek = self.file_seek(path, None).or_picture();
                self.open_file(path, seek, PagerDest::Overlay { scroll: None }, None)
                    .map(Effect::FileOp)
                    .into_iter()
                    .collect()
            }
            ActivateIntent::Edit => {
                let mut argv = shell::resolve_editor();
                if argv.is_empty() {
                    return Vec::new();
                }
                let program = argv.remove(0);
                argv.push(path.to_string_lossy().into_owned());
                super::spawn_foreground(program, argv, false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// gF on a real file opens it at the referenced line.
    #[test]
    fn gf_opens_regular_file_at_referenced_line() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().to_path_buf();
            std::fs::write(dir.join("foo.txt"), "l1\nl2\nl3\nl4\n").unwrap();
            let mut app = App::test_app(dir.clone());

            // A pane line referencing the file at line 3 (compiler/grep shape).
            app.goto_file_navigate(vec!["foo.txt:3".to_string()], dir.clone(), true);
            app.land_open_folders();

            let pager = app
                .view
                .project()
                .pager
                .as_ref()
                .expect("gF opened a pager");
            assert_eq!(
                pager.source_path.as_deref(),
                Some(dir.join("foo.txt").as_path()),
                "pager is backed by the referenced file"
            );
            assert_eq!(pager.scroll, 2, "scroll jumps to line 3 (0-indexed)");
        });
    }

    /// An app whose column lists `dir`, read straight in: `test_app` starts
    /// empty.
    fn app_listing(dir: &Path) -> App {
        let mut app = App::test_app(dir.to_path_buf());
        app.state.cur_mut().listing = crate::fs::listing::Listing::read(dir).unwrap();
        app.state.rebuild_rows();
        app
    }

    /// The file the focused column's cursor is on.
    fn cursor_file(app: &App) -> PathBuf {
        let col = app.state.cur();
        col.rows
            .get(col.cursor.index)
            .expect("a cursor row")
            .path
            .clone()
    }

    /// A repo at `<tmp>/repo` with `src/main.rs` and `src/app/x.rs`, plus a
    /// decoy `src/app/a.rs` that sorts first, so the cursor lands on `x.rs`
    /// only if `gf` put it there.
    /// Canonical, as a pane's cwd is: the listing holds canonical paths, and
    /// macOS's temp dir sits behind the `/var` symlink.
    fn repo(tmp: &Path) -> PathBuf {
        let root = tmp.canonicalize().unwrap().join("repo");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src/app")).unwrap();
        std::fs::write(root.join("src/main.rs"), "").unwrap();
        std::fs::write(root.join("src/app/x.rs"), "").unwrap();
        std::fs::write(root.join("src/app/a.rs"), "").unwrap();
        root
    }

    /// #6: a tool run from a subdirectory (`cargo` in `src/`) prints paths
    /// relative to the worktree root, which neither the pane's cwd nor the
    /// column's directory resolves.
    #[test]
    fn gf_resolves_a_path_relative_to_the_panes_worktree_root() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let root = repo(tmp.path());
            let mut app = app_listing(&root.join("src/app"));
            let lines = vec!["error[E0308]: --> src/app/x.rs:3:5".to_string()];
            app.goto_file_navigate(lines, root.join("src"), false);
            app.land_open_folders();
            assert_eq!(cursor_file(&app), root.join("src/app/x.rs"));
        });
    }

    /// With nothing nearer resolving a path, PROJECT_HOME does.
    #[test]
    fn gf_falls_back_to_project_home() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let base = tmp.path().canonicalize().unwrap();
            let home = base.join("project");
            std::fs::create_dir_all(home.join("docs")).unwrap();
            std::fs::write(home.join("docs/a.md"), "").unwrap();
            std::fs::write(home.join("docs/0.md"), "").unwrap();
            let elsewhere = base.join("elsewhere");
            std::fs::create_dir(&elsewhere).unwrap();
            let mut app = app_listing(&home.join("docs"));
            app.state.active_project_mut().home = Some(home.clone());
            app.goto_file_navigate(vec!["see docs/a.md".to_string()], elsewhere, false);
            app.land_open_folders();
            assert_eq!(cursor_file(&app), home.join("docs/a.md"));
        });
    }

    /// The newest line wins whichever base resolves it: an older path under the
    /// pane's cwd doesn't beat a newer one only the worktree root resolves.
    #[test]
    fn gf_takes_the_newest_path_whichever_base_resolves_it() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let root = repo(tmp.path());
            let mut app = app_listing(&root.join("src/app"));
            let lines = vec!["main.rs".to_string(), "src/app/x.rs:3".to_string()];
            app.goto_file_navigate(lines, root.join("src"), false);
            app.land_open_folders();
            assert_eq!(cursor_file(&app), root.join("src/app/x.rs"));
        });
    }

    /// `^a u`'s uppercase open resolves a picked path against the same bases.
    #[test]
    fn a_quick_select_open_resolves_against_the_worktree_root() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let root = repo(tmp.path());
            let mut app = app_listing(&root.join("src/app"));
            app.jump_to_pane_path("src/app/x.rs");
            app.land_open_folders();
            assert_eq!(cursor_file(&app), root.join("src/app/x.rs"));
        });
    }

    #[test]
    fn a_quick_select_open_resolves_a_path_from_the_home_folder() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let root = repo(tmp.path());
            let elsewhere = tempfile::tempdir().unwrap();
            let mut app = app_listing(elsewhere.path());
            crate::envset::set("HOME", root.to_str().unwrap());
            app.jump_to_pane_path("~/src/app/x.rs");
            app.land_open_folders();
            assert_eq!(cursor_file(&app), root.join("src/app/x.rs"));
        });
    }

    /// gF refuses a non-regular target (here: a path that doesn't resolve to a
    /// regular file) rather than reading it — the guard against a hostile
    /// /dev/zero / FIFO in pane output. Uses a directory reference, which is
    /// handled as a chdir, never an open: no pager is created.
    #[test]
    fn gf_directory_reference_does_not_open_a_pager() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            let dir = tmp.path().to_path_buf();
            let mut app = App::test_app(dir.clone());

            app.goto_file_navigate(vec![target.display().to_string()], dir, true);
            app.land_open_folders();

            assert!(
                app.view.project().pager.is_none(),
                "a directory reference chdirs, never opens a file pager"
            );
        });
    }

    /// What the pane names may be a device, which can block or stream for ever,
    /// so the loop only asks for it. A socket stands in for one: it is refused.
    #[cfg(unix)]
    #[test]
    fn gf_diverts_non_regular_file_off_the_input_thread() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            // A file under the state root is opened as a member, and refused so.
            let work = tempfile::tempdir().unwrap();
            let dir = work.path().to_path_buf();
            let sock = dir.join("s.sock");
            let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
            let mut app = App::test_app(dir);

            let seek = app.file_seek(&sock, None);
            let dest = PagerDest::Overlay { scroll: None };
            let op = app.open_file(&sock, seek, dest, None);
            assert!(matches!(
                op,
                Some(crate::app::file_ops::FileOp::OpenFolder(_))
            ));
            assert!(app.view.project().pager.is_none());
            app.open_folders(op.map(Effect::FileOp).into_iter().collect());
            assert!(app.view.project().pager.is_none());
            let said = app.flash_text().unwrap_or_default();
            assert!(said.contains("not a readable file"), "{said}");
        });
    }
}
