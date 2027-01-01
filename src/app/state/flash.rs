//! The flash: the one-line message the status row shows until something
//! replaces it.

use super::{AppState, EventKind, Origin, ProjectId};
use crate::app::{FlashKind, FlashMessage};

impl FlashMessage {
    const fn new(text: String, kind: FlashKind) -> Self {
        Self {
            text,
            kind,
            drawn: false,
        }
    }

    pub const fn error(text: String) -> Self {
        Self::new(text, FlashKind::Error)
    }

    const fn is_error(&self) -> bool {
        matches!(self.kind, FlashKind::Error)
    }
}

impl AppState {
    /// Where what's noted now comes from: the tab [`EventLog::source`] names,
    /// else the active project.
    ///
    /// [`EventLog::source`]: super::EventLog::source
    pub fn origin(&self) -> Origin {
        self.events.source.clone().unwrap_or_else(|| {
            let project = self.active_project();
            Origin {
                project: Some(project.label()),
                project_id: Some(project.id.to_string()),
                ..Origin::default()
            }
        })
    }

    /// Put `flash` on the flash line, as everything that flashes does. An error
    /// stays there until a frame has shown it: a notice that comes in the same
    /// pass isn't shown (#2677). The next error takes its place at once.
    pub fn raise(&mut self, flash: FlashMessage) {
        let unseen = |shown: &FlashMessage| shown.is_error() && !shown.drawn;
        if flash.is_error() || !self.flash.as_ref().is_some_and(unseen) {
            self.flash = Some(flash);
        }
    }

    /// A key clears the flash. It is given back when it is an error no frame has
    /// shown yet, for a key whose own message would push it off unread.
    pub fn clear_flash_for_key(&mut self) -> Option<FlashMessage> {
        self.flash.take().filter(|f| f.is_error() && !f.drawn)
    }

    /// Show `flash`, which [`Self::clear_flash_for_key`] gave back. The frame
    /// owed for the key shows it, so the next message takes its place.
    pub fn show_unseen(&mut self, flash: FlashMessage) {
        self.flash = Some(FlashMessage {
            drawn: true,
            ..flash
        });
    }

    /// A frame was written with the flash in it.
    pub const fn note_flash_drawn(&mut self) {
        if let Some(flash) = &mut self.flash {
            flash.drawn = true;
        }
    }

    /// Flash `text`, and note it in the session's event log (`:events`),
    /// where it stays after the flash is gone. A tab's flash says which.
    pub fn flash_info<S: Into<String>>(&mut self, text: S) {
        self.flash_noted(EventKind::Info, text.into());
    }

    /// Flash `text`, and note `kept` in the session's event log in its place:
    /// what is shown may say more than is kept.
    pub fn flash_info_noting(&mut self, text: String, kept: &str) {
        self.flash_as(EventKind::Info, text, kept);
    }

    /// Flash `text` as an error, and note it in the session's event log.
    pub fn flash_error<S: Into<String>>(&mut self, text: S) {
        self.flash_noted(EventKind::Error, text.into());
    }

    /// [`Self::flash_info_noting`], as an error.
    pub fn flash_error_noting(&mut self, text: String, kept: &str) {
        self.flash_as(EventKind::Error, text, kept);
    }

    fn flash_noted(&mut self, kind: EventKind, text: String) {
        let kept = text.clone();
        self.flash_as(kind, text, &kept);
    }

    fn flash_as(&mut self, kind: EventKind, text: String, kept: &str) {
        let origin = self.origin();
        self.events.note(kind, kept, &origin);
        let kind = match kind {
            EventKind::Info => FlashKind::Info,
            EventKind::Error => FlashKind::Error,
        };
        self.raise(FlashMessage::new(origin.flashed(text), kind));
    }

    /// Flash `text` with what this pass has flashed already, after an error and
    /// before anything else, and note it in the session's event log.
    pub fn flash_info_too(&mut self, text: String) {
        let origin = self.origin();
        self.events.note(EventKind::Info, &text, &origin);
        let fresh = |shown: &&mut FlashMessage| {
            !shown.drawn && !matches!(shown.kind, FlashKind::Progress(_))
        };
        match self.flash.as_mut().filter(fresh) {
            Some(shown) if shown.is_error() => shown.text = format!("{}; {text}", shown.text),
            Some(shown) => shown.text = format!("{text}; {}", shown.text),
            None => self.raise(FlashMessage::new(origin.flashed(text), FlashKind::Info)),
        }
    }

    /// Whether the flash is an error. A notice that can wait for a key, rather
    /// than only until the error has been drawn ([`Self::raise`]), waits while
    /// it is.
    pub fn error_shows(&self) -> bool {
        self.flash.as_ref().is_some_and(FlashMessage::is_error)
    }

    /// Note an event of the session's life in its log without flashing it.
    pub fn note_event(&mut self, text: &str) {
        let origin = self.origin();
        self.events.note(EventKind::Info, text, &origin);
    }

    /// Note a tab started fresh in the session's log, its command's
    /// assignments without their values; one restored is noted as it's taken
    /// back or started, so not here.
    pub fn note_tab_started(&mut self, command: &str, restored: bool) {
        if !restored {
            let shown =
                spyc_jar::clean::shown_name(&crate::shell::assignments::without_values(command));
            self.note_event(&format!("tab started: {shown}"));
        }
    }

    /// Note something that went wrong in the session's log without flashing
    /// it.
    pub fn note_error(&mut self, text: &str) {
        let origin = self.origin();
        self.events.note(EventKind::Error, text, &origin);
    }

    /// Flash a hint about what the user just did (where focus went), which
    /// tells the session's log nothing: it isn't noted.
    pub fn flash_hint<S: Into<String>>(&mut self, text: S) {
        self.raise(FlashMessage::new(text.into(), FlashKind::Info));
    }

    /// Announce work that is starting, to be replaced or cleared when it lands.
    ///
    /// A flash has no lifetime of its own — it shows until something else
    /// replaces it — so an in-flight message left behind by a completion that had
    /// nothing to say goes on claiming the work is still running.
    pub fn flash_progress<S: Into<String>>(&mut self, text: S) {
        let kind = FlashKind::Progress(self.active);
        self.raise(FlashMessage::new(text.into(), kind));
    }

    /// Drop the active project's in-flight message now that its operation has
    /// finished ([`Self::clear_progress_flash_of`]).
    pub fn clear_progress_flash(&mut self) {
        self.clear_progress_flash_of(self.active);
    }

    /// Drop the in-flight message project `id` raised, now that its operation
    /// has finished.
    ///
    /// Only ever clears a [`FlashKind::Progress`] of `id`'s, so a real message
    /// that landed in the meantime — a warning about the archive, an error —
    /// survives, as does another project's announcement of work still running.
    pub fn clear_progress_flash_of(&mut self, id: ProjectId) {
        if self
            .flash
            .as_ref()
            .is_some_and(|f| matches!(f.kind, FlashKind::Progress(owner) if owner == id))
        {
            self.flash = None;
        }
    }

    /// Flash the outcome of a "save pane contents to file" action: the
    /// saved file's basename on success, the error text on failure. Shared
    /// by the two pane-scrollback save handlers (the `PaneScrollSave` action
    /// and the `s` key in pane-scroll mode), which were byte-for-byte
    /// identical. Errors stay `flash_info` (not `flash_error`) to preserve
    /// the pre-existing presentation.
    pub fn flash_saved_file(&mut self, result: std::io::Result<std::path::PathBuf>) {
        match result {
            Ok(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.flash_info(format!("saved: {name}"));
            }
            Err(e) => self.flash_info(format!("save error: {e:#}")),
        }
    }
}
