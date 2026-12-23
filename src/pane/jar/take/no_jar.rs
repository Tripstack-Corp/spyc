//! What a take-back says when no jar is where its record names one.

use std::path::{Path, PathBuf};

use super::JarProcess;

/// A take-back that found no jar where its record says. `ended` when a fact
/// shows the jar ended: the process its record names doesn't run, or its
/// lock file is there and nothing holds it. Otherwise nothing there says
/// whether it runs: its socket and lock file are gone, as a logout's cleanup
/// leaves a jar that runs on (R4-1).
#[derive(Debug)]
pub struct NoJarToTake {
    pub socket: PathBuf,
    pub ended: bool,
}

impl NoJarToTake {
    /// What a take-back of the jar at `socket`, whose record names
    /// `process`, found once [`crate::pane::jar::held`] found no jar there.
    pub(in crate::pane::jar) fn found(socket: &Path, process: Option<JarProcess>) -> Self {
        Self {
            socket: socket.to_path_buf(),
            ended: super::shown_ended(socket, process),
        }
    }

    /// What a capture's or task's take-back says, of `whose` jar (`this
    /// task's`): one with no fact that its jar ended says its program may
    /// still run, as it may.
    pub fn said_of(&self, whose: &str) -> String {
        if self.ended {
            return format!("{whose} jar has gone, and its program's end wasn't seen");
        }
        format!(
            "{whose} jar can't be found or reached at {}, and nothing there says it ended: its \
             socket and lock file are gone, as a logout's cleanup leaves a jar that runs on, so \
             its program may still run there; nothing was started",
            self.socket.display()
        )
    }
}

/// A tab's take-back, as its stand-in says it, `[jar lost]` or, with no fact
/// that its jar ended, `[jar unreachable]` (#2061): the label a restart's
/// refusal reads (#1792).
impl std::fmt::Display for NoJarToTake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.ended {
            return f.write_str("this tab's jar has gone, and its program's end wasn't seen");
        }
        write!(
            f,
            "this tab's jar can't be found or reached at {}, and nothing there says whether it \
             ended, so its program's end wasn't seen; nothing was started",
            self.socket.display()
        )
    }
}

impl std::error::Error for NoJarToTake {}
