//! What the Model allows inside a mounted archive.
//!
//! A mount is a virtual tree: its rows carry paths that don't exist on disk until
//! a member is extracted, and its "directory" is a file. Most of spyc doesn't
//! care — sort, picks, the cursor, the `=` filter and the whole render path work
//! off rows.
//!
//! Anything that *reads* a member is no longer refused here: those ops route
//! through `archive_route`, which holds the effect back, extracts, and re-runs it.
//! What's left is the two things that can't be papered over — writing into a
//! container, and running something that has no meaning in here — plus the ops
//! whose effects never reach the screen because they don't carry a path.
//!
//! A read-only mount refuses its edits too, with its capability's reason:
//! [`AppState::mount_refusal`] is what the keys, the `:` commands and the
//! entry menu ask, and the effect screen refuses with [`read_only_refusal`]'s
//! words whatever edit reaches it.

use std::borrow::Cow;

use super::AppState;
use crate::archive::Capability;
use crate::fs::EntryKind;
use crate::keymap::Action;

impl AppState {
    /// Why `action` can't run in the mount the focused column is in; `None`
    /// outside one.
    pub fn mount_refusal(&self, action: &Action) -> Option<Cow<'static, str>> {
        let c = self.cur();
        let (mount, _) = self.mounts.resolve(&c.listing.dir)?;
        let on_file = c
            .rows
            .get(c.cursor.index)
            .is_some_and(|row| row.kind != EntryKind::Dir);
        refusal_in(action, &mount.capability, on_file)
    }

    /// The focused column's directory as a child process can start in it:
    /// inside a mount, the directory holding the outermost archive. A pty
    /// handed the mount's own path starts its child in `$HOME` instead.
    /// A column on a remote host has none here: the project's home, else its
    /// start dir.
    pub fn cur_real_dir(&self) -> &std::path::Path {
        if super::remote_dir::parse(&self.cur().listing.dir).is_some() {
            let p = self.active_project();
            return p.home.as_deref().unwrap_or(&p.start_dir);
        }
        self.mounts.real_dir(&self.cur().listing.dir)
    }
}

/// Why `action` can't run in a mount of `capability`, the cursor on a file
/// when `on_file`: [`refusal`]'s reason, or a read-only mount's for an edit.
fn refusal_in(
    action: &Action,
    capability: &Capability,
    on_file: bool,
) -> Option<Cow<'static, str>> {
    if let Some(why) = refusal(action) {
        return Some(Cow::Borrowed(why));
    }
    let edits = match action {
        Action::RemovePrompt(_) | Action::MovePrompt | Action::Drop | Action::EditInPane => true,
        // On a directory, `e` enters it.
        Action::EnterOrEdit => on_file,
        _ => false,
    };
    if !edits {
        return None;
    }
    read_only_refusal(capability).map(Cow::Owned)
}

/// What a read-only mount says when it refuses an edit: the reason its
/// capability gives. `None` for a writable one.
pub fn read_only_refusal(capability: &Capability) -> Option<String> {
    capability
        .reason()
        .map(|why| format!("archive is read-only: {why}"))
}

/// Why an action can't run inside a mount. The string is what the user sees, so
/// it says what is true rather than what is missing.
pub const fn refusal(action: &Action) -> Option<&'static str> {
    use Action as A;
    Some(match action {
        // An empty directory and a brand-new file have no bytes to stage, and the
        // journal models changes to members rather than to the tree itself.
        A::MakeDirPrompt | A::NewFilePrompt => {
            "archive: creating entries inside an archive is not supported"
        }
        A::ChmodAdd(_) => "archive: permissions are stored in the archive",

        // A shell inherits the process cwd, which stays *outside* the archive —
        // running one here would silently operate on the archive's directory.
        A::StartShell
        | A::ShellCapturedPrompt
        | A::ShellForegroundPrompt
        | A::ExecuteEntry
        | A::MakeMenu => "archive: shell commands run outside the archive",

        // A member has no history, and there is no worktree in here.
        A::GitDiff
        | A::GitDiffCached
        | A::GitDiffUnstaged
        | A::GitDiffBranch
        | A::GitDiffWholeBranch
        | A::GitBlame
        | A::GitRestore
        | A::JumpNextGitChange
        | A::JumpPrevGitChange => "archive: no git inside an archive",
        A::WorktreeNew | A::WorktreeDelete => "archive: not inside a worktree",

        // The finder walks real directories.
        A::FindFile => "archive: find is not available inside an archive",

        // A project's home and start dir are real directories: the worktree
        // tools and every new tab start there.
        A::Project(crate::keymap::ProjectAction::SetHomeHere) | A::SetStartDirHere => {
            "archive: a project's home and start dir can't be inside an archive"
        }

        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_and_view_actions_are_untouched() {
        for action in [
            Action::Down(1),
            Action::Climb,
            Action::EnterOrDisplay,
            Action::TogglePick,
            Action::SortCycle,
            Action::LimitPrompt,
            Action::SearchPrompt,
            Action::Help,
            Action::CommandPrompt,
            Action::TogglePane,
            Action::JumpMark('a'),
            Action::HarpoonJump(1),
            Action::WorktreeList,
            Action::Project(crate::keymap::ProjectAction::JumpHome),
        ] {
            assert_eq!(refusal(&action), None, "{action:?} should work in a mount");
        }
    }

    /// A project's home and start dir are real directories, which the worktree
    /// tools and new tabs start in; a container's path is not one.
    #[test]
    fn a_home_or_start_dir_inside_an_archive_is_refused() {
        for action in [
            Action::Project(crate::keymap::ProjectAction::SetHomeHere),
            Action::SetStartDirHere,
        ] {
            assert!(refusal(&action).is_some(), "{action:?} must be refused");
        }
    }

    /// A program started here runs in the process cwd, outside the archive.
    #[test]
    fn running_a_program_is_refused() {
        for action in [
            Action::StartShell,
            Action::ShellCapturedPrompt,
            Action::ShellForegroundPrompt,
            Action::ExecuteEntry,
        ] {
            assert!(refusal(&action).is_some(), "{action:?} must be refused");
        }
    }

    #[test]
    fn creating_files_and_changing_modes_are_refused() {
        for action in [
            Action::MakeDirPrompt,
            Action::NewFilePrompt,
            Action::ChmodAdd('x'),
        ] {
            assert!(refusal(&action).is_some(), "{action:?} must be refused");
        }
    }

    /// Reads are not refused here — they route through the effect screen, which
    /// extracts first and re-runs the op. Refusing them twice would make the
    /// screen unreachable.
    #[test]
    fn reads_are_left_to_the_effect_screen() {
        for action in [
            Action::Take,
            Action::PanePipeContent,
            Action::PanePipeInventory,
            Action::LongList,
            Action::FileType,
            Action::CopyPrompt,
            Action::MovePrompt,
            Action::Drop,
            Action::RemovePrompt(None),
            Action::Take,
        ] {
            assert_eq!(
                refusal(&action),
                None,
                "{action:?} is the effect screen's call, not this gate's"
            );
        }
    }

    /// Editing goes through the mount now: the member is extracted, the editor
    /// opens on that copy, and the next write-back notices the change.
    #[test]
    fn editing_a_member_is_left_to_the_mount() {
        for action in [Action::EnterOrEdit, Action::EditInPane] {
            assert_eq!(refusal(&action), None, "{action:?}");
        }
    }

    /// A shell would run in the process cwd, which stays outside the archive —
    /// the one case where doing nothing is safer than doing something plausible.
    #[test]
    fn shells_are_refused_and_say_why() {
        let why = refusal(&Action::StartShell).expect("refused");
        assert!(why.contains("outside"), "{why}");
    }

    /// A bookmark inside an archive is allowed because coming back to one works:
    /// a `ChangeDir` naming a place inside an unmounted archive mounts it first.
    /// Before that it could only dangle, so it was refused.
    #[test]
    fn bookmarks_inside_an_archive_are_allowed_now_that_they_can_be_returned_to() {
        for action in [
            Action::SetMark('a'),
            Action::JumpMark('a'),
            Action::HarpoonAppend,
            Action::HarpoonRemove,
            Action::HarpoonJump(2),
        ] {
            assert_eq!(refusal(&action), None, "{action:?}");
        }
    }

    #[test]
    fn git_actions_are_refused() {
        for action in [
            Action::GitDiff,
            Action::GitBlame,
            Action::GitRestore,
            Action::JumpNextGitChange,
        ] {
            let why = refusal(&action).expect("refused");
            assert!(why.contains("git"), "{why}");
        }
    }

    /// Every refusal is shown to the user, so each one has to name the archive
    /// and read as a statement rather than a stack trace.
    #[test]
    fn every_refusal_message_is_user_facing() {
        for action in [
            Action::MakeDirPrompt,
            Action::ChmodAdd('x'),
            Action::GitDiff,
            Action::FindFile,
            Action::StartShell,
        ] {
            let why = refusal(&action).expect("refused");
            assert!(why.starts_with("archive: "), "{why}");
            assert!(!why.ends_with('.'), "flashes don't end in a period: {why}");
        }
    }
}
