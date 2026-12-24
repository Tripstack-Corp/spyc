//! A tab's label as it was given, and the one form it is shown in.

use super::{AsGiven, shown_label};

/// A tab's label as it was given: the command's first word, the user's or an
/// agent's name for the tab, or a restore's. Kept as given for a save, a
/// restore, a comparison and the MCP calls that read it back; shown only
/// through [`TabLabel::shown`], which cleans and cuts it. It has no
/// `Display`, so no format string can show it raw.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TabLabel(String);

impl TabLabel {
    pub fn new(given: impl Into<String>) -> Self {
        Self(given.into())
    }

    /// The label as given, for storing, comparing or handing back to an
    /// agent, for the reason `_why` names; never for the screen.
    pub fn as_given(&self, _why: AsGiven) -> &str {
        &self.0
    }

    /// The label cleaned and cut ([`shown_label`]): the one form it is shown in.
    pub fn shown(&self) -> String {
        shown_label(&self.0)
    }
}

impl From<String> for TabLabel {
    fn from(given: String) -> Self {
        Self(given)
    }
}

impl From<&str> for TabLabel {
    fn from(given: &str) -> Self {
        Self::new(given)
    }
}
