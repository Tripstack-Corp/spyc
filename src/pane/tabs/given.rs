//! Why a tab's label is taken as given ([`AsGiven`]), one reason a call.

/// Why a tab's label leaves its [`super::TabLabel`] as given: the argument
/// [`super::TabLabel::as_given`] takes. One variant a call, each saying why
/// nothing shows the text raw there, so these are the list of where a label
/// is taken as given, and a new caller needs a variant of its own
/// (`label_guard` checks each is named by one call).
#[derive(Clone, Copy, Debug)]
pub enum AsGiven {
    /// `^a r`: the rename prompt's buffer starts as the label stored, the
    /// text being edited.
    Edit,
    /// An event naming a tab: its `[exited N]` stripped, then cleaned by
    /// `shown_label` around the call.
    EventNoteName,
    /// Told to the jar, which stores it.
    JarRecord,
    /// A scope claim's `owner_label`, stored; `:agent registry` cleans it
    /// where it shows it, and `mcp::answer` in an MCP answer.
    ScopeClaimOwner,
    /// `get_spyc_context`'s `pane.label`, data an agent reads back, which
    /// `mcp::answer` cleans on its way out.
    PaneContextAnswer,
    /// `report_status`'s answer naming the tab, whole: `mcp::answer` cleans
    /// it on its way out, and nothing in an answer is cut (#1977).
    ReportStatusAnswer,
    /// The same answer for a `waiting` held until the turn ends.
    HeldStatusAnswer,
    /// The event noting a pane taken back from its jar: its `[exited N]`
    /// stripped, then cleaned by `shown_label` around the call.
    TakenBackNote,
    /// Stored back without its `[exited N]` when a pane takes a stand-in's
    /// place.
    LandedTabUnmarked,
    /// A rename kept across a restart, stored back.
    RestartKeepsName,
    /// The saved tab's label, stored for `-r`.
    SessionSave,
    /// A task's title, stored; the flash naming the tab goes through
    /// `shown_label`.
    TaskTitle,
    /// Compared, to see whether the label is marked `[exited N]` already.
    ExitMarkCheck,
    /// Stored with spyc's `[exited N]` after it.
    ExitMarkStore,
    /// A test reads back what it set; only tests compile it.
    #[cfg(test)]
    ForTest,
}
