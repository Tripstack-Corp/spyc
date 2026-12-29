//! The screen in front of the effect executor for paths on another host
//! (#2182): no effect that holds one is run on this machine.
//!
//! The keys and the commands refuse first, with a sentence of their own
//! (`state::far`). This one is for what they missed: a script, an agent, a
//! prompt that was open as the column moved. Every kind of effect that names a
//! file is looked at here, and the matches have no wildcard, so that a new one
//! has to say what it names. What only reads a folder again for a column passes:
//! it finds nothing at such a path, and its landing is waited for.

use std::path::Path;

use super::{Effect, PaneInput};
use crate::app::App;
use crate::app::archive_ops::ArchiveOp;
use crate::app::file_ops::FileOp;
use crate::app::graveyard_ops::GraveyardOp;
use crate::app::inventory_ops::InventoryOp;
use crate::app::worktree_ops::WorktreeAnswer;
use crate::remote::far_path;

/// What `text` is refused for that holds a far path as a column does.
fn names_one(text: &[u8]) -> bool {
    let root = far_path::ROOT.as_bytes();
    text.windows(root.len()).any(|part| part == root)
}

fn any<'a>(paths: impl IntoIterator<Item = &'a Path>) -> bool {
    paths.into_iter().any(far_path::is_far)
}

fn file_op(op: &FileOp) -> bool {
    match op {
        FileOp::Copy { paths, dest } | FileOp::Move { paths, dest } => {
            far_path::is_far(dest) || any(paths.iter().map(AsRef::as_ref))
        }
        FileOp::RenameEach { pairs, .. } => {
            any(pairs.iter().flat_map(|(from, to)| [from.as_path(), to]))
        }
        FileOp::CopyOut(copy) => file_op(copy.op()),
        FileOp::Allowed(yes) => file_op(yes.op()),
        FileOp::PipeContent { paths, .. }
        | FileOp::LongList { paths, .. }
        | FileOp::FileType { paths } => any(paths.iter().map(AsRef::as_ref)),
        FileOp::GitRestore { repo_root, .. } => far_path::is_far(repo_root),
        FileOp::OpenSpecialFile { path, .. } => far_path::is_far(path),
        FileOp::RefreshListing { .. }
        | FileOp::Relist { .. }
        | FileOp::FindGone { .. }
        | FileOp::WhyGit(_)
        // It asks the host.
        | FileOp::OpenFolder(_) => false,
    }
}

fn graveyard_op(op: &GraveyardOp) -> bool {
    match op {
        GraveyardOp::Count { paths, .. } => any(paths.iter().map(AsRef::as_ref)),
        GraveyardOp::Archive { paths } => any(paths.iter().map(AsRef::as_ref)),
        GraveyardOp::Restore { dest, .. } => far_path::is_far(dest),
        GraveyardOp::Purge { .. }
        | GraveyardOp::PurgeAll { .. }
        | GraveyardOp::CascadeToCap { .. } => false,
    }
}

fn inventory_op(op: &InventoryOp) -> bool {
    match op {
        InventoryOp::Yank { sources } => sources
            .iter()
            .any(|from| far_path::is_far(&from.record_as) || far_path::is_far(&from.read)),
        InventoryOp::Put { dest_dir, .. } => far_path::is_far(dest_dir),
        InventoryOp::Remove { .. } | InventoryOp::Clear => false,
    }
}

fn input_names_one(input: &PaneInput) -> bool {
    match input {
        PaneInput::Bytes(bytes) | PaneInput::ConfirmedPipe { bytes, .. } => names_one(bytes),
        PaneInput::Paste { text } => names_one(text.as_bytes()),
        PaneInput::Paths(paths) => any(paths.iter().map(|p| p.path.as_path())),
        PaneInput::Prompt(text) => any(text.paths()),
        PaneInput::Key(_) | PaneInput::KeyRelease(_) | PaneInput::Held => false,
    }
}

/// Whether `effect` would do something here with a path on another host.
fn names_far(effect: &Effect) -> bool {
    match effect {
        Effect::FileOp(op) => file_op(op),
        Effect::Graveyard(op) => graveyard_op(op),
        Effect::Inventory(op) => inventory_op(op),
        // Only a mount takes a path the user is at; the others follow one.
        Effect::Archive(op) => matches!(op, ArchiveOp::Mount { path, .. } if far_path::is_far(path)),
        Effect::ForegroundExec { program, args, cwd, .. } => {
            cwd.as_deref().is_some_and(far_path::is_far)
                || args.iter().chain([program]).any(|arg| names_one(arg.as_bytes()))
        }
        Effect::CopyToClipboard { text, .. } | Effect::CopyToPagerClipboard { text, .. } => {
            names_one(text.as_bytes())
        }
        Effect::SendToPane { input, .. } => input_names_one(input),
        Effect::SendToCapture { bytes } => names_one(bytes),
        Effect::EditProjectConfig { anchor, .. } | Effect::NameProject { anchor, .. } => {
            far_path::is_far(anchor)
        }
        Effect::OpenDiskTree { root } => far_path::is_far(root),
        Effect::SetProcessCwd { dir } => far_path::is_far(dir),
        Effect::OpenImage(op) => far_path::is_far(&op.path),
        Effect::ReadMakefile(read) => far_path::is_far(read.path()),
        Effect::Worktree(answer) => match answer {
            WorktreeAnswer::New { dir, home, .. } => {
                far_path::is_far(dir) || home.as_deref().is_some_and(far_path::is_far)
            }
            WorktreeAnswer::Remove(tree) => far_path::is_far(tree),
        },
        // It asks the host.
        Effect::ChangeDir { .. }
        // In the folder of the process, which is never on another host.
        | Effect::SavePagerOutput { .. }
        // They name no file of the user's list.
        | Effect::AgentHud(_)
        | Effect::PasteFromClipboard
        | Effect::SetMouseMode { .. }
        | Effect::SetKeyEventTypes { .. }
        | Effect::AwayRecap(_)
        | Effect::SaveLearned(_)
        | Effect::SetTerminalTitle { .. }
        | Effect::NameSession { .. }
        | Effect::AskOrphanJarsAgain
        | Effect::DiscardOrphanJars { .. }
        | Effect::RunTabsWithoutJars
        | Effect::Notify { .. }
        | Effect::ReadPaneText { .. }
        | Effect::RenderMermaid(_)
        | Effect::IndexTranscriptImages(_)
        | Effect::CaptureClipboardImage(_)
        | Effect::ShowImageBytes(_)
        | Effect::OpenTranscriptImage(_)
        | Effect::Remote(_)
        | Effect::ReadPaneInfo(_) => false,
        #[cfg(unix)]
        Effect::SignalGroup { .. } | Effect::SignalPane { .. } | Effect::SignalCapture { .. } => {
            false
        }
    }
}

impl App {
    /// `effect`, unless it is of a file on another host, which is said.
    pub(super) fn screen_far_effect(&mut self, effect: Effect) -> Option<Effect> {
        if let Effect::SavePagerOutput { .. } = effect
            && let Some(why) = self.state.refused_there("save a file")
        {
            self.set_active_pager_flash(why);
            return None;
        }
        if !names_far(&effect) {
            return Some(effect);
        }
        // What it was to work on is picked again.
        self.drop_effect(&effect);
        self.state.flash_error(
            "not done: it is of a file on another host, where spyc only looks at files",
        );
        None
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::ClipMsg;

    /// Whatever asked for it, an effect with a far path in any of its places
    /// is held back, and the same one with a path here runs.
    #[test]
    fn an_effect_on_a_far_path_never_runs() {
        let far = far_path::held("box", Path::new("/srv/a")).unwrap();
        let effects = |at: &Path| {
            let (at, here) = (at.to_path_buf(), PathBuf::from("/tmp/x"));
            let text = format!("cat '{}'", at.display());
            vec![
                Effect::FileOp(FileOp::Copy {
                    paths: vec![at.clone()],
                    dest: here.clone(),
                }),
                Effect::FileOp(FileOp::Move {
                    paths: vec![here.clone()],
                    dest: at.clone(),
                }),
                Effect::FileOp(FileOp::RenameEach {
                    pairs: vec![(here, at.clone())],
                    is_move: true,
                }),
                Effect::FileOp(FileOp::LongList {
                    paths: vec![at.clone()],
                    title: String::new(),
                }),
                Effect::Graveyard(GraveyardOp::Archive {
                    paths: vec![at.clone()],
                }),
                Effect::Inventory(InventoryOp::put(at.clone(), Vec::new())),
                Effect::ForegroundExec {
                    program: "sh".into(),
                    args: vec!["-c".into(), text.clone()],
                    pause_after: false,
                    subshell: false,
                    cwd: None,
                },
                Effect::CopyToClipboard {
                    text,
                    ok: ClipMsg::Prompt,
                },
                Effect::OpenDiskTree { root: at.clone() },
                Effect::SetProcessCwd { dir: at },
            ]
        };
        for effect in effects(&far) {
            assert!(names_far(&effect), "{effect:?}");
        }
        for effect in effects(Path::new("/srv/a")) {
            assert!(!names_far(&effect), "{effect:?}");
        }
    }
}
