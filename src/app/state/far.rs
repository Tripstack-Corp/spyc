//! What the Model allows in a column on another host (#2182), which only
//! reads there.
//!
//! The column's folder is a path no local operation can reach
//! (`crate::remote::far_path`), so a leak fails. The screens here are what the
//! user meets instead: a key, a `:` command, a binding or an effect that would
//! write, run a program or pick a file is refused with one sentence that names the
//! host. A path is copied, and typed into a tab, as `host:/path`, never as one that
//! could be here; a tab on that host gets it as it is there. Each is decided for
//! every [`Action`] and every command by name, so a new one doesn't pass for want of
//! a thought: one in neither list is refused, and fails `each_key_is_decided` or
//! `each_command_is_decided`.
//!
//! What needs a folder here, the process, a saved session, a tab a script opens,
//! goes by the column's last local one ([`Commander::local_dir`]). A new tab of the
//! user's opens on the host (`app::remote_tabs`).

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use super::commander::Commander;
use super::{AppState, Side};
use crate::app::View;
use crate::fs::Listing;
use crate::keymap::user::BoundAction;
use crate::keymap::{Action, ProjectAction};
use crate::remote::far_path;
use crate::state::{Cursor, Mark};

impl Commander {
    /// Whether it shows a folder on another host.
    pub fn is_far(&self) -> bool {
        far_path::is_far(&self.listing.dir)
    }

    /// The folder here that stands for it: its own, or while it is on another
    /// host the last one it was in.
    pub fn local_dir(&self) -> &Path {
        self.last_local.as_deref().unwrap_or(&self.listing.dir)
    }
}

impl AppState {
    /// Why `action` can't run where the user works, in an archive or on
    /// another host; `None` where it can.
    pub fn place_refusal(&self, action: &Action) -> Option<Cow<'static, str>> {
        if far_path::is_far(self.asked_dir()) {
            return self.refused_there(refused(action)?).map(Cow::Owned);
        }
        self.mount_refusal(action)
    }

    /// Why the `:` command `name` can't run on another host; `None` where it can.
    pub fn command_refusal(&self, name: &str) -> Option<String> {
        self.refused_there(command_refused(name)?)
    }

    /// The sentence for `what`, which a column that is on another host doesn't
    /// do; `None` for one that is here.
    pub fn refused_there(&self, what: &str) -> Option<String> {
        refusal(self.asked_dir(), what)
    }

    /// The host the user works on and the folder there, as it is there; `None` on
    /// this machine.
    pub fn far_folder(&self) -> Option<(String, PathBuf)> {
        let (host, folder) = far_path::split(self.asked_dir())?;
        Some((host.to_string(), folder))
    }

    /// How many columns, in every open project, show a folder on `host`.
    pub fn columns_on(&self, host: &str) -> usize {
        self.open_projects()
            .flat_map(|p| std::iter::once(&p.left).chain(&p.right))
            .filter(|c| far_path::split(&c.listing.dir).is_some_and(|(on, _)| on == host))
            .count()
    }

    /// `:marks`: a line for each.
    pub(super) fn marks_listed(&self) -> Vec<String> {
        let line = |(key, mark): (&String, &Mark)| {
            let focus = mark.focus.as_deref().map(place_shown);
            let focus = focus.map_or_else(String::new, |entry| format!("  → {entry}"));
            let key = spyc_jar::clean::seen(key);
            format!("  {key}  {}{focus}", place_shown(&mark.dir))
        };
        self.marks.entries.iter().map(line).collect()
    }

    /// Put `side` in the folder of another host that was read, as going to one
    /// here does: its picks, filter, git and cursor are the last folder's.
    pub(super) fn install_far(&mut self, side: Side, listing: Listing) {
        let left = self.col(side).listing.dir.clone();
        let went = self.focused_side() == side && !self.col(side).unread;
        if went && left != listing.dir {
            self.active_project_mut().prev_dir = Some(left);
        }
        if listing.truncated {
            self.flash_info(format!(
                "large folder: showing the first {} names",
                listing.entries.len()
            ));
        }
        self.install_listing(side, listing);
        self.drop_opening(side);
        let col = self.col_mut(side);
        col.git.set(None, std::collections::HashMap::new());
        col.git_cache.current_repo_root = None;
        col.picks.clear();
        col.temp_filter = None;
        col.pending_ghosts.clear();
        col.cursor = Cursor::new();
        col.view = View::Dir;
        self.rebuild_rows_for(side);
    }

    /// The folder here that stands for `side`'s as it leaves for `to`; `None`
    /// for one that stays here.
    pub(super) fn left_behind(&self, side: Side, to: &Path) -> Option<PathBuf> {
        let col = self.col(side);
        far_path::is_far(to).then(|| self.mounts.real_dir(col.local_dir()).to_path_buf())
    }
}

/// The sentence for `what` in `dir`, on another host; `None` for one here. Short
/// enough for a line of 80.
pub fn refusal(dir: &Path, what: &str) -> Option<String> {
    if !far_path::is_far(dir) {
        return None;
    }
    let host = far_path::split(dir).map_or("another host", |(host, _)| host);
    let host = spyc_jar::clean::seen(host);
    if what == CONTENTS {
        return Some(format!(
            "can't {what} from {host} to a pane: ^a s types its path"
        ));
    }
    if what == RUN {
        return Some(format!(
            "can't {what} on {host} from the list: ^a c opens a shell there"
        ));
    }
    Some(format!(
        "can't {what} on {host}: spyc only looks at files there"
    ))
}

/// `path` whole, `host:/path` for one on another host. What doesn't show in it is
/// escaped.
fn place_shown(path: &Path) -> String {
    far_path::shown(path).unwrap_or_else(|| spyc_jar::clean::seen(&path.to_string_lossy()))
}

const COPY: &str = "copy or yank files";
const PICK: &str = "pick files";
const RUN: &str = "run a command";
const GIT: &str = "use git";
const INVENTORY: &str = "use the inventory or the graveyard";
const HARPOON: &str = "pin files with harpoon";
const SAVE: &str = "save a file";
/// Of a file there, which would have to be read for it.
const CONTENTS: &str = "send a file's contents";

/// What a column on another host doesn't do, in words that follow "can't".
/// `None` for what it does, and for what isn't about its folder. One that
/// neither [`works`] nor has words is refused, and fails `each_key_is_decided`.
const fn refused(action: &Action) -> Option<&'static str> {
    if works(action) {
        return None;
    }
    Some(words(action))
}

/// Said of a key nobody decided on.
const UNDECIDED: &str = "do that";

const fn words(action: &Action) -> &'static str {
    use Action as A;
    match action {
        A::CopyPrompt | A::Take | A::Untake | A::Drop => COPY,
        A::MovePrompt => "move or rename files",
        A::RemovePrompt(_) => "delete files",
        A::MakeDirPrompt | A::NewFilePrompt => "make files or folders",
        A::ChmodAdd(_) => "change permissions",
        A::TogglePick
        | A::PickPatternPrompt
        | A::PickToggleAll
        | A::JumpNextPick
        | A::JumpPrevPick => PICK,
        A::ToggleInventoryView | A::EmptyInventory | A::OpenGraveyardView => INVENTORY,
        A::ExecuteEntry
        | A::ShellCapturedPrompt
        | A::ShellForegroundPrompt
        | A::StartShell
        | A::MakeMenu => RUN,
        A::EditInPane => "edit files",
        A::DisplayInPane | A::VsplitToggle => "open a file beside a pane",
        A::HarpoonAppend | A::HarpoonRemove => HARPOON,
        A::Project(_) | A::SetStartDirHere => "have a project's home",
        A::PanePipeContent => CONTENTS,
        A::PaneScrollSave => SAVE,
        A::GitDiff
        | A::GitDiffCached
        | A::GitDiffUnstaged
        | A::GitDiffBranch
        | A::GitDiffWholeBranch
        | A::GitBlame
        | A::GitRestore
        | A::JumpNextGitChange
        | A::JumpPrevGitChange
        | A::JumpWorktreeRoot
        | A::WorktreeList
        | A::WorktreeNew
        | A::WorktreeDelete => GIT,
        _ => UNDECIDED,
    }
}

const fn works(action: &Action) -> bool {
    use Action as A;
    match action {
        A::Project(project) => project_works(*project),
        // The list itself: `navigate` opens a far folder and a far file.
        A::Up(_)
        | A::Down(_)
        | A::Left(_)
        | A::Right(_)
        | A::PageUp
        | A::PageDown
        | A::GotoFirst
        | A::GotoLast
        | A::EnterOrDisplay
        | A::EnterOrEdit
        | A::Climb
        // The host tells of its files (`navigate::far_told`).
        | A::LongList
        | A::FileType
        | A::ToggleMask(_)
        | A::LimitPrompt
        | A::SearchPrompt
        | A::SearchNext
        | A::SearchPrev
        | A::SortCycle
        | A::Redraw
        // To a folder that has a name of its own.
        | A::Home
        | A::JumpPrompt
        | A::SetMark(_)
        | A::JumpMark(_)
        | A::JumpPrevDir
        | A::JumpStartDir
        | A::HarpoonJump(_)
        | A::HarpoonOpenMenu
        | A::GotoFile
        | A::GotoFileLine
        // The host looks for the names, by `spyc` there.
        | A::FindFile
        | A::QuickSelectOpen
        | A::OpenSecondCommander
        | A::CloseSecondCommander
        | A::VsplitReopen
        // The path with its host.
        | A::YankPaths
        | A::YankDir
        // The path, as the tab has it.
        | A::PaneSendSelection
        // About spyc, its panes and what they printed.
        | A::CommandPrompt
        | A::YankPrompt
        | A::YankLastPrompt
        | A::YankScrollback
        | A::Date
        | A::Version
        | A::ShowMemory
        | A::ColorToggle
        | A::SetEnvPrompt
        | A::ToggleActivity
        | A::Help
        | A::About
        | A::ReloadConfig
        | A::TogglePane
        | A::PaneFocusDown
        | A::PaneFocusUp
        | A::PaneSendPrefix
        | A::PaneSendEsc
        | A::PaneSendCtrlW
        | A::PaneGrow
        | A::PaneShrink
        | A::TogglePaneZoom
        | A::PaneScrollEnter
        | A::PaneCloseTab
        | A::PaneTabByIndex(_)
        | A::PaneNextTab
        | A::PanePrevTab
        | A::PaneLastTab
        | A::PaneRenameTab
        | A::PaneTabMoveLeft
        | A::PaneTabMoveRight
        // A tab there, in the folder shown.
        | A::PaneNewTab
        | A::PaneNewTabAskCwd
        | A::ResumePane
        // In the tab's own folder, not the column's.
        | A::PaneRestartTab
        | A::PaneForkTab
        | A::PaneStartHeld
        | A::PaneToggleSuspend
        | A::PaneToTask
        | A::PaneInfo
        | A::PanePipeInventory
        | A::PaneSendHeld
        | A::PaneDropHeld
        | A::VsplitToggleHeight
        | A::VsplitFocusLeft
        | A::VsplitFocusRight
        | A::ToggleDim
        | A::OpenImageGallery
        | A::OpenThinkingHistory
        | A::OpenTaskViewer
        | A::ReopenLastBuffer
        | A::ContextMenu
        | A::PaneContextMenu
        | A::Quit
        | A::Detach
        | A::MacroRecordReserved
        | A::Noop => true,
        _ => false,
    }
}

const fn project_works(project: ProjectAction) -> bool {
    use ProjectAction as P;
    match project {
        P::SetHomeHere => false,
        P::JumpHome
        | P::Open
        | P::Close
        | P::List
        | P::Attention
        | P::Board
        | P::Hosts
        | P::Last
        | P::Next
        | P::Prev
        | P::ByIndex(_) => true,
    }
}

/// What a user's own binding does that isn't done there, before it is one of
/// spyc's actions or commands, which answer for themselves.
pub const fn binding_refused(bound: &BoundAction) -> Option<&'static str> {
    match bound {
        BoundAction::UnixCmd(_) => Some(RUN),
        BoundAction::PatternPick(_) => Some(PICK),
        BoundAction::Plain(_)
        | BoundAction::Prompt(_)
        | BoundAction::Jump(_)
        | BoundAction::ToggleMaskFixed(_)
        | BoundAction::Command(_)
        // What a script asks for is an action or a command.
        | BoundAction::Lua(_) => None,
    }
}

/// The `:` commands that would act on the column's folder, and what each would
/// do. `!` and `;` are refused where they are read.
const COMMANDS_REFUSED: [(&str, &str); 10] = [
    ("archive", "open an archive"),
    ("chmod", "change permissions"),
    ("diff", GIT),
    ("exec", RUN),
    ("graveyard", INVENTORY),
    ("grep", "search in files"),
    ("make", RUN),
    ("undo", "bring files back"),
    ("why-git", GIT),
    ("!", RUN),
];

/// The `:` commands that work there. `:project` and `:startdir` refuse a folder
/// there themselves (`AppState::resolve_dir_arg`), as they take one here too.
const COMMANDS_THAT_WORK: [&str; 55] = [
    "about",
    "activity",
    "agent",
    "attach",
    "bnext",
    "board",
    "bprev",
    "cd",
    // Of the tab's agent, not of the column's folder.
    "copy-answer",
    "date",
    "detach",
    "dump-scrollback",
    "events",
    "fg",
    "filetype",
    "hints",
    "hooks",
    "images",
    "limit",
    "log",
    "longlist",
    "lua",
    "marks",
    "mouse",
    "name",
    "notify",
    "order",
    "pane-info",
    "pane-to-task",
    "pause",
    "project",
    "prompt",
    "q",
    "quit",
    "remote",
    "resume",
    "set",
    "setenv",
    "skill",
    "sort",
    "start-held",
    "startdir",
    "startup-tabs",
    "stderr",
    "tab",
    "tab-order",
    "task",
    "task-drop",
    "task-to-pane",
    "unsetenv",
    "upgrade",
    "version",
    "whoami",
    "why-status",
    "yank-lines",
];

/// What the command `name` would do that isn't done there. One in neither list
/// is refused.
fn command_refused(name: &str) -> Option<&'static str> {
    if name.starts_with(['!', ';']) {
        return Some(RUN);
    }
    if COMMANDS_THAT_WORK.contains(&name) {
        return None;
    }
    let listed = COMMANDS_REFUSED.iter().find(|(n, _)| *n == name);
    Some(listed.map_or("do that", |(_, what)| *what))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::command_table::COMMAND_TABLE;

    /// Every command is in one of the lists, once: a new one has to be thought
    /// about for a column on another host.
    #[test]
    fn each_command_is_decided() {
        for spec in COMMAND_TABLE {
            let refused = COMMANDS_REFUSED.iter().filter(|(n, _)| *n == spec.name);
            let works = COMMANDS_THAT_WORK.iter().filter(|n| **n == spec.name);
            let lists = refused.count() + works.count();
            assert_eq!(lists, 1, ":{} is in {lists} of the lists", spec.name);
        }
        let gone = |name: &&str| *name != "!" && !COMMAND_TABLE.iter().any(|s| s.name == *name);
        let named = COMMANDS_REFUSED.iter().map(|(n, _)| n);
        let left: Vec<_> = named
            .chain(&COMMANDS_THAT_WORK)
            .filter(|n| gone(n))
            .collect();
        assert!(left.is_empty(), "no such commands: {left:?}");
        for line in ["!ls", ";ls", "!", "a-new-one"] {
            assert!(command_refused(line).is_some(), "{line}");
        }
    }

    /// Every key works there or has words for why it doesn't, and never both: a
    /// new one has to be thought about for a column on another host.
    #[test]
    fn each_key_is_decided() {
        use strum::IntoEnumIterator as _;
        // `Space`'s have a list of their own, with no wildcard.
        let unclear: Vec<_> = Action::iter()
            .filter(|action| !matches!(action, Action::Project(_)))
            .filter(|action| works(action) == (words(action) != UNDECIDED))
            .collect();
        assert!(unclear.is_empty(), "in both or in none: {unclear:?}");
        let home = Action::Project(ProjectAction::SetHomeHere);
        assert!(refused(&home).is_some());
    }

    /// What an archive refuses for its files not being on disk, a host does too, but
    /// for `F`: a host looks for the names itself.
    #[test]
    fn what_an_archive_refuses_a_host_does() {
        use strum::IntoEnumIterator as _;
        for action in Action::iter() {
            let finds = matches!(action, Action::FindFile);
            if super::super::archive::refusal(&action).is_some() && !finds {
                assert!(refused(&action).is_some(), "{action:?}");
            }
        }
    }

    #[test]
    fn a_refusal_is_one_sentence_that_names_the_host() {
        let dir = far_path::held("box", Path::new("/srv")).unwrap();
        assert_eq!(
            refusal(&dir, RUN).as_deref(),
            Some("can't run a command on box from the list: ^a c opens a shell there")
        );
        assert_eq!(refusal(Path::new("/srv"), RUN), None);
    }
}
