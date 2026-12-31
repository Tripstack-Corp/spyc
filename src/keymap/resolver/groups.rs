//! The rows of the long popups, `^a`'s and `^w`'s and the leader's, under the
//! headings they are shown under. A row can't be added without a heading, and
//! what a key does is said in the words left once the heading is read. Within a
//! heading the rows are in the order of use, not of the keys.
//!
//! A row is left out while its key can do nothing ([`KeyFacts`]); the key itself
//! is bound as ever. Rows that stay in all the same:
//!
//! - `j` and `k`, and with a split `a h` and `b l`: one of each pair is where the
//!   keyboard is, and the other alone would read as if it were gone;
//! - `!`, where nobody waits: that it says so is an answer.

use super::{ChordEntry, PanePrefix, PendingSeq};
use crate::keymap::action::{Action, ProjectAction};

/// Rows of a popup under one heading, which is empty in a popup without any.
#[derive(Debug, Clone)]
pub struct HintGroup {
    pub heading: &'static str,
    pub rows: Vec<HintRow>,
}

/// One row: what its key does, in the popup's own words.
#[derive(Debug, Clone)]
pub struct HintRow {
    pub entry: ChordEntry,
    pub label: &'static str,
}

/// What `^a F` makes of the active tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fork {
    /// Nothing: this kind of tab can't be forked, or none is open.
    Nothing,
    /// A tab that goes on with a copy of the conversation.
    Conversation,
    /// Another tab of the same command: a shell's, say.
    Copy,
}

/// What the rows depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyFacts {
    /// A pane tab is open.
    pub tab: bool,
    /// More than one is, to step between.
    pub several_tabs: bool,
    /// The active tab's program is agy, whose thinking `^a t` shows.
    pub agy: bool,
    pub fork: Fork,
    /// Lines wait for the active tab's program.
    pub held: bool,
    /// The inventory has something in it.
    pub inventory: bool,
    /// The list is split in two columns.
    pub split: bool,
    /// The right column can show a file: no second list is in it.
    pub previews: bool,
    /// More than one project is open.
    pub several_projects: bool,
    /// The project in view has a home.
    pub home: bool,
}

impl KeyFacts {
    /// Every row there is.
    pub const ALL: Self = Self {
        tab: true,
        several_tabs: true,
        agy: true,
        fork: Fork::Conversation,
        held: true,
        inventory: true,
        split: true,
        previews: true,
        several_projects: true,
        home: true,
    };
}

/// The rows of `table` whose condition holds, each `(shown, entry, label)`.
fn group<const N: usize>(
    heading: &'static str,
    table: [(bool, ChordEntry, &'static str); N],
) -> HintGroup {
    let rows = table.into_iter().filter(|(shown, ..)| *shown);
    HintGroup {
        heading,
        rows: rows
            .map(|(_, entry, label)| HintRow { entry, label })
            .collect(),
    }
}

/// The leader's rows, `Space` from the list and `^a Space` from the pane: the
/// workspace, its projects, and spyc itself.
pub(super) fn leader(f: &KeyFacts) -> Vec<HintGroup> {
    use Action as A;
    use ChordEntry::{Act, Range, Sub};
    use ProjectAction as P;
    let project = |keys, action| Act(keys, A::Project(action));
    let several = f.several_projects;
    vec![
        group(
            "Projects",
            [
                (several, project("]", P::Next), "next"),
                (several, project("[", P::Prev), "previous"),
                (
                    several,
                    project("Space", P::Last),
                    "the last one you were in",
                ),
                (
                    several,
                    Range("1-9", A::Project(P::ByIndex(1))),
                    "project 1 to 9",
                ),
                (true, project("j", P::List), "list them"),
                (true, project("n", P::Open), "open a directory as one"),
                (several, project("x", P::Close), "close this one"),
            ],
        ),
        group(
            "This project",
            [
                (
                    true,
                    Sub("w", "worktree", PendingSeq::Worktree),
                    "worktrees",
                ),
                (f.home, project("p", P::JumpHome), "go to its home"),
                (true, project("P", P::SetHomeHere), "make this its home"),
                (true, Act("m", A::MakeMenu), "make targets"),
            ],
        ),
        group(
            "Agents and hosts",
            [
                (true, project("!", P::Attention), "agent that needs you"),
                (true, project("b", P::Board), "every agent"),
                (true, project("h", P::Hosts), "remote hosts"),
            ],
        ),
        group(
            "spyc",
            [
                (true, Act("?", A::Help), "every key"),
                (true, Act("s", A::ShowMemory), "session info"),
                (true, Act("d", A::Detach), "detach (spyc runs on)"),
                (true, Act("a", A::About), "about"),
            ],
        ),
    ]
}

/// The pane prefix's rows, `^a`'s or `^w`'s: the pane, its tabs and the split.
/// The two differ only in the keys that send the prefix itself to the pane.
pub(super) fn pane(prefix: PanePrefix, f: &KeyFacts) -> Vec<HintGroup> {
    use Action as A;
    use ChordEntry::{Act, Range, Sub};
    let (send_prefix, a_plain_prefix) = match prefix {
        PanePrefix::CtrlA => (Act("↓", A::PaneSendPrefix), "a plain ^a"),
        PanePrefix::CtrlW => (Act("↓ ^w", A::PaneSendCtrlW), "a plain ^w"),
    };
    let sized = f.tab || f.split;
    let fork = match f.fork {
        Fork::Copy => "open a copy",
        Fork::Conversation | Fork::Nothing => "fork the conversation",
    };
    vec![
        group(
            "Go",
            [
                (f.tab, Act("j", A::PaneFocusDown), "the pane"),
                (f.tab, Act("k", A::PaneFocusUp), "the list"),
                (f.split, Act("a h", A::VsplitFocusLeft), "column a (left)"),
                (f.split, Act("b l", A::VsplitFocusRight), "column b (right)"),
                (
                    true,
                    Act("!", A::Project(ProjectAction::Attention)),
                    "agent that needs you",
                ),
                (
                    true,
                    Sub("Space", "global menu", PendingSeq::Leader),
                    "global menu",
                ),
            ],
        ),
        group(
            "Layout",
            [
                (sized, Act("z", A::TogglePaneZoom), "zoom the pane"),
                (sized, Act("+", A::PaneGrow), "taller pane"),
                (sized, Act("-", A::PaneShrink), "shorter pane"),
                (f.tab, Act("\\", A::TogglePane), "show or hide pane"),
                (f.previews, Act("|", A::VsplitToggle), "vertical split"),
                (f.split, Act("f", A::VsplitToggleHeight), "split's height"),
                (true, Act("d", A::ToggleDim), "dim the inactive one"),
            ],
        ),
        group(
            "Read the pane",
            [
                (f.tab, Act("v", A::PaneScrollEnter), "scroll its history"),
                (f.tab, Act("u", A::QuickSelectOpen), "pick a URL or path"),
                (f.tab, Act("g", A::OpenImageGallery), "images it received"),
                (f.agy, Act("t", A::OpenThinkingHistory), "agy's thinking"),
            ],
        ),
        group(
            "Tabs",
            [
                (f.several_tabs, Act("n ]", A::PaneNextTab), "next"),
                (f.several_tabs, Act("p [", A::PanePrevTab), "previous"),
                (
                    f.several_tabs,
                    Range("1-9", A::PaneTabByIndex(1)),
                    "tab 1 to 9",
                ),
                (true, Act("c", A::PaneNewTab), "new"),
                (true, Act("C", A::PaneNewTabAskCwd), "new, asking where"),
                (f.tab, Act("r", A::PaneRenameTab), "rename"),
                (f.tab, Act("R", A::PaneRestartTab), "restart"),
                (f.fork != Fork::Nothing, Act("F", A::PaneForkTab), fork),
                (f.tab, Act("x", A::PaneCloseTab), "close"),
                (f.tab, Act(".", A::PaneContextMenu), "this tab's menu"),
            ],
        ),
        group(
            "Send to the pane",
            [
                (f.tab, Act("s", A::PaneSendSelection), "the selection"),
                (f.tab, Act("P", A::PanePipeContent), "the file's contents"),
                (
                    f.tab && f.inventory,
                    Act("i", A::PanePipeInventory),
                    "the inventory's contents",
                ),
                (f.tab, Act("Esc", A::PaneSendEsc), "a plain Esc"),
                (f.tab, send_prefix, a_plain_prefix),
                (f.held, Act(">", A::PaneSendHeld), "the held lines"),
                (f.held, Act("Del", A::PaneDropHeld), "drop the held lines"),
            ],
        ),
    ]
}
