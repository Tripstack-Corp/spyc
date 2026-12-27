//! What a pane sends its program: a key, encoded as the program asked
//! ([`super::kitty`]), and raw bytes (a paste, a mouse report). A tab taken
//! back from its jar holds both, in the order they came, while it waits for
//! the jar to say who turned the kitty keyboard flags on, and sends them once
//! the answer lands, each key encoded by it (#1448): a Shift+Enter meant for
//! an agent never goes out as a plain Enter that submits its prompt. The loop
//! goes on drawing meanwhile. The wait is the jar's own describe bound; past
//! it the pane takes the group in front, as it does with no answer, and says
//! so for the event log.
//!
//! A paste waits for the replay too, and what follows it waits behind it:
//! whether the program asked for pastes to be marked is known once the pane
//! has read up to where its jar was, and a shell handed a paste without its
//! marks runs its lines (#2607).

use super::{Pane, input, preview_bytes};

/// What a taken-back tab holds while its jar's answer is awaited.
pub(super) enum Held {
    Key(crossterm::event::KeyEvent),
    Bytes(Vec<u8>),
    /// A paste's text, marked by the program's mode as it goes.
    Paste(String),
    /// A confirmed file-pipe's payload.
    Pipe(Vec<u8>),
}

/// What a pane holds for its jar's answer, in the order it came. A tab taken
/// back again while it holds some hands it on to the pane that replaces it
/// ([`Pane::take_held_input`], [`Pane::carry_held_input`]).
#[derive(Default)]
pub struct HeldInput(pub(super) Vec<Held>);

impl HeldInput {
    /// How much was typed, a key as one byte.
    pub(crate) fn bytes(&self) -> usize {
        let len = |held: &Held| match held {
            Held::Key(_) => 1,
            Held::Bytes(bytes) | Held::Pipe(bytes) => bytes.len(),
            Held::Paste(text) => text.len(),
        };
        self.0.iter().map(len).sum()
    }
}

impl Pane {
    /// Forward a crossterm key to the child as ANSI bytes; held, in order,
    /// while a taken-back tab awaits its jar's answer.
    pub fn send_key(&mut self, key: crossterm::event::KeyEvent) -> anyhow::Result<()> {
        if self.holding() {
            self.held_input.0.push(Held::Key(key));
            return Ok(());
        }
        self.send_key_now(key)
    }

    /// Write arbitrary bytes to the child (e.g. paste, or send-selection);
    /// held, in order, while a taken-back tab awaits its jar's answer.
    pub fn send_bytes(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        if self.holding() {
            self.held_input.0.push(Held::Bytes(bytes.to_vec()));
            return Ok(());
        }
        self.send_bytes_now(bytes)
    }

    /// Paste `text`, in bracketed-paste markers when the child has the mode on;
    /// held, in order, while a taken-back tab awaits its jar's answer or has
    /// yet to read the replay that says the mode.
    pub fn send_paste(&mut self, text: &str) -> anyhow::Result<()> {
        if self.holding() || !self.host.replay_ended() {
            self.held_input.0.push(Held::Paste(text.to_owned()));
            return Ok(());
        }
        self.send_paste_now(text)
    }

    /// Whether the program wants pastes marked, when this pane knows: not
    /// while the replay is unread and nothing read so far asked for marks, and
    /// never on a stand-in, which reads none of the program's output: "off"
    /// from one would undo what the jar's snapshot says.
    pub fn known_paste_mode(&self) -> Option<bool> {
        let on = self.bracketed_paste_enabled();
        let jar = self.host.snapshot_sink();
        (on || jar.is_some_and(|jar| jar.replay_ended())).then_some(on)
    }

    /// Deliver the payload of a confirmed file-pipe prompt through the same
    /// worker; held, in order, like the rest.
    pub(crate) fn send_confirmed_pipe(&mut self, bytes: Vec<u8>) -> anyhow::Result<()> {
        if self.holding() {
            self.held_input.0.push(Held::Pipe(bytes));
            return Ok(());
        }
        self.host.write_confirmed_pipe(bytes)
    }

    /// What this pane holds for its jar's answer, taken: for the pane that
    /// takes its place when its tab is taken back again.
    pub fn take_held_input(&mut self) -> HeldInput {
        std::mem::take(&mut self.held_input)
    }

    /// What this pane's jar never took, its connection ended (#2535), then what
    /// the pane holds: for the pane that takes its jar back.
    pub fn take_undelivered_input(&mut self) -> HeldInput {
        let unsent = self.host.take_unsent_input();
        let mut all: Vec<Held> = unsent.into_iter().map(Held::Bytes).collect();
        all.append(&mut self.held_input.0);
        HeldInput(all)
    }

    /// Whether what this pane holds has nowhere left to go: its jar or program
    /// has ended, and why is known. A tab whose lease lapsed is taken back, and
    /// what it holds goes on to the pane that takes its place.
    pub(crate) fn left_for_good(&self) -> bool {
        self.is_closed() && !self.starting && self.exit_status().is_some() && !self.lease_lapsed()
    }

    /// How many bytes typed into this pane reached no program: those a link to
    /// another host lost (`PtyHost::undelivered_input`), and those held on a
    /// stand-in or [left for good](Self::left_for_good).
    pub(crate) fn undelivered_input(&self) -> usize {
        let held = if self.starting || self.left_for_good() {
            self.held_input.bytes()
        } else {
            0
        };
        self.host.undelivered_input() + held
    }

    /// Whether something typed waits here for the jar, or for the pane that
    /// takes this one's place, and would go with this spyc.
    pub(crate) const fn holds_input(&self) -> bool {
        !self.held_input.0.is_empty()
    }

    /// The bytes [`Self::undelivered_input`] counts, when the user wasn't told
    /// of that many as the tab was to move; told by this.
    pub(crate) fn undelivered_unsaid(&self) -> Option<usize> {
        let bytes = self.undelivered_input();
        self.host.tell_undelivered(bytes).then_some(bytes)
    }

    /// Hold `earlier`, what the pane this one replaces held, ahead of what
    /// this one holds, and send it as this pane's own once nothing is awaited.
    pub fn carry_held_input(&mut self, earlier: HeldInput) {
        let later = std::mem::replace(&mut self.held_input, earlier);
        self.held_input.0.extend(later.0);
    }

    /// [`Self::carry_held_input`] on the stand-in of a tab taken back while it
    /// may be typed at: from here on it holds what is sent as well (#2535).
    pub fn hold_input(&mut self, earlier: HeldInput) {
        self.carry_held_input(earlier);
        self.holds_input = true;
        self.ours = true;
    }

    /// Whether this is the stand-in of a tab whose program this spyc had, and
    /// takes back, or is to start, a restored tab's once its earlier one was
    /// found ended: a Claude is still to be typed its `/resume` once it lands.
    pub(crate) fn stands_in_for_ours(&self) -> bool {
        self.starting && (self.ours || self.start_found_ended())
    }

    /// This stand-in is for a program this spyc starts.
    pub(crate) const fn is_for_a_start(&mut self) {
        self.ours = true;
    }

    /// [`Self::send_key`], now.
    fn send_key_now(&mut self, key: crossterm::event::KeyEvent) -> anyhow::Result<()> {
        // One read, shared by the encoding and the trace below — a trace field
        // disagreeing with the bytes it annotates would misdirect the next
        // investigation rather than settle it.
        let app_cursor = self.application_cursor();
        let bytes = match self.kitty_key(key) {
            Some(bytes) => bytes,
            // Legacy keys have no release: sent, it would type the key again.
            None if key.kind == crossterm::event::KeyEventKind::Release => return Ok(()),
            None => input::encode_key(key, app_cursor),
        };
        if !bytes.is_empty() {
            if crate::key_trace::is_enabled() {
                crate::key_trace::log_tx(&format!(
                    "send_key code={:?} mods={:?} bytes={} app_cursor={app_cursor}",
                    key.code,
                    key.modifiers,
                    preview_bytes(&bytes),
                ));
            }
            self.host.write_all(&bytes)?;
        }
        Ok(())
    }

    /// [`Self::send_paste`], now.
    fn send_paste_now(&mut self, text: &str) -> anyhow::Result<()> {
        let bytes = super::paste::paste_bytes_for_pane(text, self.bracketed_paste_enabled());
        self.send_bytes_now(&bytes)
    }

    /// [`Self::send_bytes`], now.
    fn send_bytes_now(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        if crate::key_trace::is_enabled() {
            crate::key_trace::log_tx(&format!(
                "send_bytes len={} preview={}",
                bytes.len(),
                preview_bytes(bytes),
            ));
        }
        self.host.write_all(bytes)
    }

    /// Whether input waits: for the jar's answer, taken first if it has come,
    /// behind a paste, or on a stand-in for the pane that replaces it.
    fn holding(&mut self) -> bool {
        self.settle_kitty_answer();
        self.holds_input || self.kitty_answer_pending() || self.paste_waits()
    }

    /// Whether a paste is held that the replay, not yet read, says how to send.
    fn paste_waits(&self) -> bool {
        !self.host.replay_ended()
            && self
                .held_input
                .0
                .iter()
                .any(|h| matches!(h, Held::Paste(_)))
    }

    /// Take the jar's answer if it has come, or drop it once moot, and with
    /// none awaited, nor a paste's replay, send what was held, in the order it
    /// came. A stand-in holds what it was handed for the pane that replaces it,
    /// and sends nothing.
    pub(super) fn settle_kitty_answer(&mut self) {
        self.take_kitty_answer();
        if self.starting
            || self.kitty_answer_pending()
            || self.held_input.0.is_empty()
            || self.paste_waits()
        {
            return;
        }
        for held in std::mem::take(&mut self.held_input).0 {
            let sent = match held {
                Held::Key(key) => self.send_key_now(key),
                Held::Bytes(bytes) => self.send_bytes_now(&bytes),
                Held::Paste(text) => self.send_paste_now(&text),
                Held::Pipe(bytes) => self.host.write_confirmed_pipe(bytes),
            };
            if let Err(e) = sent {
                crate::spyc_debug!("input held for the jar's answer not sent: {e:#}");
            }
        }
    }

    /// Why what was typed while the jar's answer was awaited went by the
    /// program in front, once: for the event log.
    pub const fn take_kitty_note(&mut self) -> Option<String> {
        self.kitty_note.take()
    }
}
