//! A column that browses a remote host (#2182): where it is, and what the
//! Model allows there.
//!
//! A remote column's directory is its far path under [`ROOT`], a place
//! under `/dev/null` that no directory can be in: every local read, write,
//! watch or `chdir` handed one fails, so nothing in a remote column falls
//! back to this machine's file of the same name. Its rows come from the
//! host's listing, installed by [`AppState::install_far_listing`]; what reads
//! or writes the host goes through `app::remote_files::column`.

use std::path::{Path, PathBuf};

use super::{AppState, Side};
use crate::app::View;
use crate::fs::{Entry, Listing};
use crate::keymap::Action;
use crate::remote::far_list::FarListing;
use crate::state::Cursor;

// SPYC-TRAP(remote-column-root): a remote column's directory is a path under
// `/dev/null`, so a local op handed it fails rather than reading or writing
// this machine's file of the same name.
/// Where a remote column's directories are: `ROOT/<host>/<far path>`.
pub const ROOT: &str = "/dev/null/spyc-remote";

/// Far directory `far` on `host` as a column holds it; `None` for a host
/// name that isn't one path component or a far path that isn't absolute.
pub fn local_path(host: &str, far: &str) -> Option<PathBuf> {
    let plain = !host.is_empty() && !host.contains('/') && host != "." && host != "..";
    if !plain || !far.starts_with('/') {
        return None;
    }
    let mut path = Path::new(ROOT).join(host);
    let rest = far.trim_start_matches('/');
    if !rest.is_empty() {
        path.push(rest);
    }
    Some(path)
}

/// The host and far path a remote column's `path` stands for.
pub fn parse(path: &Path) -> Option<(String, String)> {
    let rest = path.strip_prefix(ROOT).ok()?;
    let mut parts = rest.components();
    let host = parts.next()?.as_os_str().to_str()?.to_string();
    let far = parts.as_path().to_str()?;
    Some((host, format!("/{far}")))
}

/// `path` as spyc shows a remote one, `host:path`; `None` for a local one.
pub fn shown(path: &Path) -> Option<String> {
    parse(path).map(|(host, far)| format!("{host}:{far}"))
}

/// `far`, listed on `host`, as a column's listing.
pub fn listing_of(host: &str, far: &FarListing) -> Option<Listing> {
    let dir = local_path(host, &far.dir)?;
    let entries = far
        .entries
        .iter()
        .map(|e| Entry {
            path: dir.join(&e.name),
            name: e.name.clone(),
            kind: e.kind,
            size: e.size,
            mtime: e.modified(),
        })
        .collect();
    Some(Listing {
        dir,
        entries,
        truncated: far.truncated,
    })
}

impl AppState {
    /// The host and far directory column `side` shows, when it is on one.
    pub fn remote_at(&self, side: Side) -> Option<(String, String)> {
        parse(&self.col(side).listing.dir)
    }

    /// Why `action` can't run in the focused column on a remote host: its
    /// files are the host's, and `action` works on this machine's. `None`
    /// in a local column, and for what a remote column does itself.
    pub fn remote_refusal(&self, action: &Action) -> Option<String> {
        if self.cur().view != View::Dir {
            return None;
        }
        let shown = shown(&self.cur().listing.dir)?;
        let what = refused(action)?;
        Some(format!(
            "{shown} is another host's: {what} works on this machine's files only"
        ))
    }

    /// `:cd`'s `host:dir`, `host` one `[remote.hosts]` names, as a column's
    /// path; `None` when `raw` names no such host.
    pub fn far_dir_named(&self, raw: &str) -> Option<Result<PathBuf, String>> {
        let (host, dir) = raw.split_once(':')?;
        if !self.active_project().config.remote.hosts.contains_key(host) {
            return None;
        }
        Some(local_path(host, dir).ok_or_else(|| {
            format!("name the directory on {host} from the root, as {host}:/path")
        }))
    }

    /// Install `listing`, read on its host, into `side`: as a `chdir`
    /// does when it is another directory (picks, filter and cursor reset, git
    /// cleared), else keeping the cursor on its file. `focus` puts the cursor
    /// on that row.
    pub fn install_far_listing(&mut self, side: Side, listing: Listing, focus: Option<&Path>) {
        let truncated = listing.truncated;
        let moved = self.col(side).listing.dir != listing.dir;
        let focused = self.focused_side() == side;
        if moved && focused && !self.in_background {
            self.active_project_mut().prev_dir = Some(self.col(side).listing.dir.clone());
        }
        let at = self
            .col(side)
            .rows
            .get(self.col(side).cursor.index)
            .map(|r| r.path.clone());
        self.install_listing(side, listing);
        let col = self.col_mut(side);
        col.far_note = None;
        if moved {
            col.git.set(None, std::collections::HashMap::new());
            col.git_cache.current_repo_root = None;
            col.picks.clear();
            col.temp_filter = None;
            col.pending_ghosts.clear();
            col.cursor = Cursor::new();
            col.view = View::Dir;
        }
        self.rebuild_rows_for(side);
        let keep = focus.map(Path::to_path_buf).or(if moved { None } else { at });
        if let Some(path) = keep
            && let Some(i) = self.col(side).rows.iter().position(|r| r.path == path)
        {
            self.col_mut(side).cursor.index = i;
        }
        if truncated {
            self.flash_info(format!(
                "listing capped at {} entries — directory has more",
                crate::fs::listing::MAX_ENTRIES
            ));
        }
    }
}

/// What a remote column refuses, named as the user knows it.
const fn refused(action: &Action) -> Option<&'static str> {
    use Action as A;
    Some(match action {
        A::CopyPrompt => "copying",
        A::MovePrompt => "moving and renaming",
        A::RemovePrompt(_) => "removing",
        A::MakeDirPrompt => "making a directory",
        A::NewFilePrompt => "making a file",
        A::ChmodAdd(_) => "changing permissions",
        A::EditInPane | A::DisplayInPane => "opening in the editor or pager",
        A::LongList => "the long listing",
        A::FileType => "the file type",
        A::StartShell
        | A::ShellCapturedPrompt
        | A::ShellForegroundPrompt
        | A::ExecuteEntry
        | A::MakeMenu => "running a command",
        A::GitDiff
        | A::GitDiffCached
        | A::GitDiffUnstaged
        | A::GitDiffBranch
        | A::GitDiffWholeBranch
        | A::GitBlame
        | A::GitRestore
        | A::JumpNextGitChange
        | A::JumpPrevGitChange => "git",
        A::WorktreeNew | A::WorktreeDelete | A::JumpWorktreeRoot => "a worktree",
        A::FindFile => "find",
        A::HarpoonAppend => "harpoon",
        A::PanePipeContent => "sending a file's text",
        A::Project(crate::keymap::ProjectAction::SetHomeHere) | A::SetStartDirHere => {
            "a project's home or start dir"
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_far_directory_round_trips_through_its_column_path() {
        let path = local_path("buildbox", "/home/me/src").unwrap();
        assert_eq!(path, Path::new("/dev/null/spyc-remote/buildbox/home/me/src"));
        assert_eq!(
            parse(&path),
            Some(("buildbox".to_string(), "/home/me/src".to_string()))
        );
        assert_eq!(shown(&path).as_deref(), Some("buildbox:/home/me/src"));
        let root = local_path("buildbox", "/").unwrap();
        assert_eq!(parse(&root), Some(("buildbox".into(), "/".into())));
    }

    #[test]
    fn a_local_path_is_no_remote_column() {
        assert_eq!(parse(Path::new("/home/me/src")), None);
        assert_eq!(parse(Path::new("/dev/null")), None);
        assert_eq!(parse(Path::new(ROOT)), None);
    }

    #[test]
    fn a_host_or_path_that_cant_be_one_is_refused() {
        assert_eq!(local_path("a/b", "/x"), None);
        assert_eq!(local_path("", "/x"), None);
        assert_eq!(local_path("..", "/x"), None);
        assert_eq!(local_path("buildbox", "relative"), None);
    }

    /// No local directory can be under the root: a local op handed a remote
    /// column's path fails instead of finding this machine's file.
    #[test]
    fn nothing_local_is_under_the_root() {
        let path = local_path("buildbox", "/tmp").unwrap();
        assert!(!path.exists());
        assert!(std::fs::read_dir(&path).is_err());
        assert!(std::fs::create_dir_all(&path).is_err());
    }

    #[test]
    fn writes_shells_and_git_are_refused_and_browsing_is_not() {
        for action in [
            Action::CopyPrompt,
            Action::MovePrompt,
            Action::RemovePrompt(None),
            Action::MakeDirPrompt,
            Action::NewFilePrompt,
            Action::ChmodAdd('x'),
            Action::StartShell,
            Action::GitDiff,
            Action::WorktreeNew,
            Action::FindFile,
        ] {
            assert!(refused(&action).is_some(), "{action:?} must be refused");
        }
        for action in [
            Action::Down(1),
            Action::Climb,
            Action::EnterOrDisplay,
            Action::TogglePick,
            Action::Take,
            Action::Drop,
            Action::SortCycle,
            Action::LimitPrompt,
            Action::SearchPrompt,
            Action::ToggleMask(1),
        ] {
            assert_eq!(refused(&action), None, "{action:?} works in a remote column");
        }
    }

    #[test]
    fn a_far_listing_becomes_rows_under_the_column_path() {
        let far = FarListing {
            dir: "/srv/app".into(),
            truncated: false,
            entries: vec![crate::remote::far_list::FarEntry {
                name: "main.rs".into(),
                kind: crate::fs::EntryKind::File,
                size: 3,
                mtime: 1,
            }],
        };
        let listing = listing_of("box", &far).unwrap();
        assert_eq!(listing.dir, Path::new("/dev/null/spyc-remote/box/srv/app"));
        assert_eq!(
            listing.entries[0].path,
            Path::new("/dev/null/spyc-remote/box/srv/app/main.rs")
        );
    }
}
