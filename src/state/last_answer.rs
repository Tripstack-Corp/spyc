//! The last answer an agent gave, as its own session file has it: what
//! `:copy-answer` copies. Each agent's reader finds it from the file's end
//! (`answer.rs` beside its transcript reader).
//!
//! An answer is the text of one message of the agent's, its Markdown as
//! written: never a tool call, a result, its thinking, a subagent's words or
//! what the agent's program said in its place.

/// What an agent's reader found.
pub type Found = Result<LastAnswer, NoAnswer>;

#[derive(Debug, PartialEq, Eq)]
pub struct LastAnswer {
    pub text: String,
    pub since: Since,
}

/// What the file says came after the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Since {
    /// Its turn ended, or nothing says that it goes on.
    Nothing,
    /// The agent works: a turn is open.
    Works,
    /// A later answer that was stopped midway.
    CutShort,
}

/// Why there is no answer to copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// The session file can't be read.
    NoFile,
    /// It got shorter or was written over while it was read.
    Changed,
    NoneYet(Since),
    /// The agent cut the answer short in its file, and the whole of it is in
    /// no other.
    CutInFile,
}

/// `text` without the blank lines around it, `None` when nothing is left.
pub fn trimmed(text: &str) -> Option<&str> {
    let text = text.trim_start_matches(['\n', '\r']).trim_end();
    (!text.trim_start().is_empty()).then_some(text)
}

#[cfg(test)]
#[path = "last_answer_tests.rs"]
mod tests;
