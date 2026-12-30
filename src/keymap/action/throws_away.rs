//! Which actions take something of the user's away: a key left over from before a question
//! was read never does one (`app::file_ops::still`).

use super::{Action, ProjectAction};

impl Action {
    /// Whether it removes, purges, empties or moves files, items, pins or a mark, or ends what
    /// runs in a tab, a column or a project. One that asks first counts too: a `y` typed on
    /// may answer it.
    ///
    /// Every action is named, so that a new one has to answer. The arms are lines of a list,
    /// each short enough for the function to stay under its length guard.
    #[allow(clippy::match_same_arms)]
    pub const fn throws_away(&self) -> bool {
        match self {
            // What the inventory holds, and putting it down, which takes it out.
            Self::Untake | Self::Drop | Self::EmptyInventory => true,
            Self::MovePrompt | Self::RemovePrompt(_) | Self::WorktreeDelete => true,
            Self::HarpoonRemove | Self::PaneCloseTab | Self::PaneRestartTab => true,
            // The mark that was there, an editor or a pager open in the column, and the lines a
            // tab holds.
            Self::SetMark(_) | Self::CloseSecondCommander | Self::PaneDropHeld => true,
            Self::Project(project) => project.throws_away(),

            Self::Up(_) | Self::Down(_) | Self::Left(_) | Self::Right(_) => false,
            Self::PageUp | Self::PageDown | Self::GotoFirst | Self::GotoLast => false,
            Self::EnterOrDisplay | Self::EnterOrEdit | Self::ExecuteEntry => false,
            Self::Climb | Self::Home | Self::JumpPrompt | Self::FindFile => false,
            // Picks are marks on the list, and what they mark stays.
            Self::TogglePick | Self::PickPatternPrompt | Self::PickToggleAll => false,
            Self::Take | Self::ToggleInventoryView | Self::OpenGraveyardView => false,
            Self::YankPrompt | Self::YankLastPrompt | Self::YankScrollback => false,
            Self::YankPaths | Self::YankDir => false,
            Self::ToggleMask(_) | Self::LimitPrompt | Self::CommandPrompt => false,
            Self::ShellCapturedPrompt | Self::ShellForegroundPrompt | Self::StartShell => false,
            Self::ChmodAdd(_) | Self::CopyPrompt | Self::MakeDirPrompt => false,
            Self::NewFilePrompt | Self::LongList | Self::FileType | Self::SortCycle => false,
            Self::SearchPrompt | Self::SearchNext | Self::SearchPrev => false,
            Self::JumpMark(_) | Self::JumpPrevDir => false,
            Self::JumpStartDir | Self::JumpWorktreeRoot | Self::SetStartDirHere => false,
            Self::EditInPane | Self::DisplayInPane | Self::SetEnvPrompt => false,
            Self::Date | Self::Version | Self::ShowMemory | Self::ColorToggle => false,
            Self::ToggleActivity | Self::Help | Self::About | Self::ReloadConfig => false,
            Self::TogglePane | Self::ResumePane | Self::PaneFocusDown => false,
            Self::PaneFocusUp | Self::PaneSendSelection | Self::PaneSendPrefix => false,
            Self::PaneSendEsc | Self::PaneSendCtrlW | Self::PaneGrow | Self::PaneShrink => false,
            Self::TogglePaneZoom | Self::PaneScrollEnter | Self::PaneScrollSave => false,
            Self::PaneNewTab | Self::PaneNewTabAskCwd | Self::PaneTabByIndex(_) => false,
            Self::PaneNextTab | Self::PanePrevTab | Self::PaneLastTab => false,
            Self::PaneTabMoveLeft | Self::PaneTabMoveRight => false,
            Self::PaneRenameTab | Self::PaneForkTab | Self::PaneToggleSuspend => false,
            Self::PaneToTask | Self::PaneInfo | Self::PaneStartHeld => false,
            Self::PanePipeContent | Self::PanePipeInventory | Self::PaneSendHeld => false,
            Self::VsplitToggle | Self::VsplitToggleHeight | Self::VsplitFocusLeft => false,
            Self::VsplitReopen | Self::VsplitFocusRight | Self::ToggleDim => false,
            Self::OpenSecondCommander | Self::QuickSelectOpen => false,
            Self::OpenImageGallery | Self::OpenThinkingHistory => false,
            Self::HarpoonJump(_) | Self::HarpoonAppend | Self::HarpoonOpenMenu => false,
            Self::WorktreeList | Self::WorktreeNew | Self::MakeMenu => false,
            Self::GitDiff | Self::GitDiffCached | Self::GitDiffUnstaged => false,
            Self::GitDiffBranch | Self::GitDiffWholeBranch | Self::GitBlame => false,
            Self::GitRestore | Self::JumpNextGitChange | Self::JumpPrevGitChange => false,
            Self::JumpNextPick | Self::JumpPrevPick => false,
            Self::GotoFile | Self::GotoFileLine | Self::Redraw => false,
            // Leaving keeps the session, and says so where something would end.
            Self::Quit | Self::Detach | Self::MacroRecordReserved => false,
            Self::OpenTaskViewer | Self::ReopenLastBuffer => false,
            Self::ContextMenu | Self::PaneContextMenu | Self::Noop => false,
        }
    }
}

impl ProjectAction {
    const fn throws_away(self) -> bool {
        match self {
            Self::Close => true,
            Self::JumpHome
            | Self::SetHomeHere
            | Self::Open
            | Self::List
            | Self::Attention
            | Self::Board
            | Self::Hosts
            | Self::Last
            | Self::Next
            | Self::Prev
            | Self::ByIndex(_) => false,
        }
    }
}
