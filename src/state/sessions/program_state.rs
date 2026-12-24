//! What a tab's save knew of its program (#1869): saved in one step with the
//! jar fields beside it, so a restore of a save taken mid-restart neither
//! starts a copy beside the restart's program nor reads the program that
//! restart replaced as the tab's.

use serde::{Deserialize, Serialize};

/// What a tab's save knew of its program (`SavedTab::program_state`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedProgramState {
    /// The file was written before spyc saved this. Never written.
    #[default]
    WrittenBefore,
    /// It runs, its end unseen.
    Running,
    /// A kill went to it, its end unseen.
    ToldToEnd,
    /// Its exit was seen, or it never started.
    Ended,
    /// A start in its place was in flight, its jar not yet confirmed.
    Starting,
    /// That, the program it replaces told to end.
    StartingTold,
    /// A restore's fresh copy of a tab another spyc runs, which starts as a
    /// new tab does. Never written.
    Fresh,
}

impl<'de> Deserialize<'de> for SavedProgramState {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // A state a later spyc adds reads as `Running`, what a save writes for
        // a program that may still run: a restore looks for the program the
        // save names, and with none named it refuses to start the tab, so no
        // copy starts beside what may run and the session still loads (#1438).
        // A non-string is a corrupt file and still errors.
        Ok(match String::deserialize(d)?.as_str() {
            "written_before" => Self::WrittenBefore,
            "told_to_end" => Self::ToldToEnd,
            "ended" => Self::Ended,
            "starting" => Self::Starting,
            "starting_told" => Self::StartingTold,
            "fresh" => Self::Fresh,
            _ => Self::Running,
        })
    }
}

impl SavedProgramState {
    /// Whether a save leaves this out: it names nothing a save knew.
    // Serde's skip callback receives a reference to the field.
    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub const fn unwritten(&self) -> bool {
        matches!(self, Self::WrittenBefore | Self::Fresh)
    }
}
