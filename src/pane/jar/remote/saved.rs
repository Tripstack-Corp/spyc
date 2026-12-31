//! A tab on another host as a saved session records it, and read back.

use std::path::Path;

use super::{FarJar, FarTab};
use crate::state::sessions::{SavedProgramState, SavedRemote};

impl FarTab {
    /// The tab `id` a saved session records as `saved`, in the far directory
    /// `cwd`, its program `ran` so.
    pub fn from_saved(id: &str, saved: &SavedRemote, cwd: &Path, ran: SavedProgramState) -> Self {
        use SavedProgramState::{Running, StartingTold, ToldToEnd};
        let tab = Self::new(id, &saved.host, None).in_folder(cwd);
        *tab.lock() = FarJar {
            socket: saved.socket.clone(),
            instance: saved.instance.clone(),
            gone: ran == SavedProgramState::Ended,
            asked: true,
            heard: matches!(ran, Running | ToldToEnd) || !saved.instance.is_empty(),
            signal_restarts: matches!(ran, ToldToEnd | StartingTold),
            ..FarJar::default()
        };
        tab
    }

    /// This tab, just read from a save, a shell's or an agent's: a signal that no
    /// quit sent starts it again too.
    #[must_use]
    pub fn runs_no_command(self) -> Self {
        self.lock().signal_restarts = true;
        self
    }

    /// What a saved session records of it: no jar once that has gone.
    pub fn saved(&self) -> SavedRemote {
        if self.jar().may_run() {
            return self.named();
        }
        SavedRemote {
            host: self.host.clone(),
            ..SavedRemote::default()
        }
    }

    /// What a save records of it once its program was seen to end, and as what:
    /// ended, by the jar that ran it, gone or not, so that the save says that it
    /// ran (`SavedTab::says_it_ran`). Where spyc never heard that jar no save can
    /// name it, so the save says what it did before the end: that it runs.
    pub fn saved_ended(&self) -> (SavedProgramState, SavedRemote) {
        if self.jar().instance.is_empty() {
            (SavedProgramState::Running, self.saved())
        } else {
            (SavedProgramState::Ended, self.named())
        }
    }

    /// Its last jar, gone or not.
    fn named(&self) -> SavedRemote {
        let jar = self.jar();
        SavedRemote {
            host: self.host.clone(),
            instance: jar.instance,
            socket: jar.socket,
        }
    }
}
