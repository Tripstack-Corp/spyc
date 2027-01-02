//! What a take-back says when no jar is where its record names one, and a
//! restart when this spyc has no token for the jar there.

use std::path::{Path, PathBuf};

use super::JarProcess;

/// A take-back that found no jar where its record says. `ended` when a fact
/// shows the jar ended: the process its record names doesn't run, or its
/// lock file is there and nothing holds it. Otherwise nothing there says
/// whether it runs: its socket and lock file are gone, as a logout's cleanup
/// leaves a jar that runs on.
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
            return format!("{whose} jar has gone, and spyc didn't see its program end");
        }
        format!(
            "can't find {whose} jar at {}. Its program may still run there; nothing was started",
            self.socket.display()
        )
    }
}

/// A tab's take-back, as its stand-in says it, `jar lost` or, with no fact
/// that its jar ended, `jar unreachable` (#2061): the label a restart's
/// refusal reads (#1792).
impl std::fmt::Display for NoJarToTake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.ended {
            return f.write_str("this tab's jar has gone, and spyc didn't see its program end");
        }
        write!(
            f,
            "can't find this tab's jar at {}, and spyc didn't see its program end; nothing was \
             started",
            self.socket.display()
        )
    }
}

impl std::error::Error for NoJarToTake {}

/// This spyc has no token for the jar at the path it names, so can't end
/// its program there.
#[derive(Debug)]
pub struct NoToken(pub PathBuf);

impl std::fmt::Display for NoToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "spyc has lost its token for the jar at {}, so can't end its program; nothing was \
             started",
            self.0.display()
        )
    }
}

impl std::error::Error for NoToken {}
