//! What a pane sends its program: a key, encoded as the program asked
//! ([`super::kitty`]), and raw bytes (a paste, a mouse report). A tab taken
//! back from its jar holds both, in the order they came, while it waits for
//! the jar to say who turned the kitty keyboard flags on, and sends them once
//! the answer lands, each key encoded by it (G8h, decision A, #1448): a
//! Shift+Enter meant for an agent never goes out as a plain Enter that
//! submits its prompt. The loop goes on drawing meanwhile. The wait is the
//! jar's own describe bound; past it the pane takes the group in front, as it
//! does with no answer, and says so for the event log.

use super::{Pane, input, preview_bytes};

/// What a taken-back tab holds while its jar's answer is awaited.
pub(super) enum Held {
    Key(crossterm::event::KeyEvent),
    Bytes(Vec<u8>),
}

impl Pane {
    /// Forward a crossterm key to the child as ANSI bytes; held, in order,
    /// while a taken-back tab awaits its jar's answer.
    pub fn send_key(&mut self, key: crossterm::event::KeyEvent) -> anyhow::Result<()> {
        if self.holding() {
            self.held_input.push(Held::Key(key));
            return Ok(());
        }
        self.send_key_now(key)
    }

    /// Write arbitrary bytes to the child (e.g. paste, or send-selection);
    /// held, in order, while a taken-back tab awaits its jar's answer.
    pub fn send_bytes(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        if self.holding() {
            self.held_input.push(Held::Bytes(bytes.to_vec()));
            return Ok(());
        }
        self.send_bytes_now(bytes)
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

    /// Whether input waits for the jar's answer, taken first if it has come.
    fn holding(&mut self) -> bool {
        self.settle_kitty_answer();
        self.kitty_owner_asked.is_some()
    }

    /// Take the jar's answer if it has come, or drop it once moot, and with
    /// none awaited send what was held, in the order it came.
    pub(super) fn settle_kitty_answer(&mut self) {
        self.drop_moot_kitty_answer();
        if self.kitty_keyboard_flags() != 0 {
            self.land_kitty_owner();
        }
        if self.kitty_owner_asked.is_some() || self.held_input.is_empty() {
            return;
        }
        for held in std::mem::take(&mut self.held_input) {
            let sent = match held {
                Held::Key(key) => self.send_key_now(key),
                Held::Bytes(bytes) => self.send_bytes_now(&bytes),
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
