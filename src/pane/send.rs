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
//!
//! A tab that is starting holds what is typed the same way, for the program it
//! is to run, and hands it to the pane that lands, where it waits until the
//! program has said how it wants its input ([`super::early`]). There a `^c`
//! drops what was held before it, as in a terminal's line, and goes on.

use super::early::{Early, Landed, Needs, try_again_in};
use super::{Pane, input, preview_bytes};
use std::time::Instant;

/// The most a tab that is starting holds: far more than anyone types ahead, and well under what
/// a program's input queue takes at once.
const HELD_MOST: usize = 1 << 20;

/// What a tab holds: one starting, or taken back while its jar's answer is
/// awaited.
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
/// ([`Pane::take_held_input`], [`Pane::carry_held_input`]). The second is
/// whether some was refused past [`HELD_MOST`]: nothing typed after that is
/// held either, or it would go without what came before it.
#[derive(Default)]
pub struct HeldInput(pub(super) Vec<Held>, bool);

impl Held {
    /// How much was typed, a key as one byte.
    const fn len(&self) -> usize {
        match self {
            Self::Key(_) => 1,
            Self::Bytes(bytes) | Self::Pipe(bytes) => bytes.len(),
            Self::Paste(text) => text.len(),
        }
    }
}

impl HeldInput {
    /// How much was typed, a key as one byte.
    pub(crate) fn bytes(&self) -> usize {
        self.0.iter().map(Held::len).sum()
    }
}

impl Pane {
    /// Forward a crossterm key to the child as ANSI bytes; held, in order,
    /// while a taken-back tab awaits its jar's answer or the tab's program is
    /// yet to say how it wants its keys. That program had no key's press yet, so
    /// a release is dropped.
    pub fn send_key(&mut self, key: crossterm::event::KeyEvent) -> anyhow::Result<()> {
        if self.holds_for_its_start() {
            if key.kind == crossterm::event::KeyEventKind::Release {
                return Ok(());
            }
            if interrupts(key) {
                self.held_input = HeldInput::default();
                // A program that runs is interrupted now, not once it has
                // asked for something.
                if !self.starting {
                    return self.send_key_now(key);
                }
            }
        }
        if self.holding() {
            return self.hold(Held::Key(key));
        }
        self.send_key_now(key)
    }

    /// Write arbitrary bytes to the child (e.g. paste, or send-selection);
    /// held, in order, while a taken-back tab awaits its jar's answer.
    pub fn send_bytes(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        if self.holding() {
            return self.hold(Held::Bytes(bytes.to_vec()));
        }
        self.send_bytes_now(bytes)
    }

    /// Paste `text`, in bracketed-paste markers when the child has the mode on;
    /// held, in order, while a taken-back tab awaits its jar's answer or has
    /// yet to read the replay that says the mode.
    pub fn send_paste(&mut self, text: &str) -> anyhow::Result<()> {
        if self.holding() || !self.host.replay_ended() {
            return self.hold(Held::Paste(text.to_owned()));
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
            return self.hold(Held::Pipe(bytes));
        }
        self.host.write_confirmed_pipe(bytes)
    }

    /// Hold `input` behind what is held, unless that is too much for a program
    /// that has yet to start.
    fn hold(&mut self, input: Held) -> anyhow::Result<()> {
        let HeldInput(_, refused) = &self.held_input;
        let much = *refused || self.held_input.bytes() + input.len() > HELD_MOST;
        if much && self.holds_for_its_start() {
            self.held_input.1 = true;
            anyhow::bail!(
                "this tab holds at most {} MiB until its program takes it: this wasn't kept, nor \
                 is anything typed until then",
                HELD_MOST >> 20
            );
        }
        self.held_input.0.push(input);
        Ok(())
    }

    /// Type `bytes` ahead of what is held: spyc's own `/resume`, which what was
    /// typed as the tab started waits for.
    pub fn send_ahead(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        if self.early.is_some() {
            return self.send_bytes_now(bytes);
        }
        self.send_bytes(bytes)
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
        HeldInput(all, std::mem::take(&mut self.held_input.1))
    }

    /// Whether what this pane holds has nowhere left to go: its jar or program
    /// has ended, and why is known. A tab whose lease lapsed is taken back, and
    /// what it holds goes on to the pane that takes its place; not one whose link
    /// to another host dropped, which sends nothing again.
    pub(crate) fn left_for_good(&self) -> bool {
        self.is_closed()
            && !self.starting
            && self.exit_status().is_some()
            && (!self.lease_lapsed() || self.host.link_dropped())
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
        self.held_input.1 |= later.1;
    }

    /// Take `held`, typed as the tab started, for the program this pane runs:
    /// it goes once that says how it wants its input ([`super::early`]).
    pub fn take_early(&mut self, held: HeldInput, of: Landed) {
        if held.0.is_empty() {
            return;
        }
        self.carry_held_input(held);
        self.early = Some((Instant::now(), Early::new(of, self.adopted())));
    }

    /// Whether the tab's `/resume` is still to be typed, ahead of what it holds
    /// from its start.
    pub(crate) const fn set_resuming(&mut self, resuming: bool) {
        if let Some((_, early)) = &mut self.early {
            early.resuming = resuming;
        }
    }

    /// How much of what was typed as the tab started its program never had, it
    /// having ended or gone out of reach: once. What a dropped link left stays
    /// counted, as the rest of what that lost is ([`Self::undelivered_input`]).
    pub(crate) fn take_never_read(&mut self) -> Option<usize> {
        if self.early.is_none() || !self.left_for_good() {
            return None;
        }
        self.early = None;
        let bytes = self.held_input.bytes();
        if !self.host.link_dropped() {
            self.held_input = HeldInput::default();
        }
        Some(bytes).filter(|bytes| *bytes > 0)
    }

    /// Whether what is typed is held for a program this tab has yet to start,
    /// or that hasn't had any of it: never one that runs and is taken back.
    fn holds_for_its_start(&self) -> bool {
        let early = self.early.as_ref();
        (self.starting && !self.holds_input) || early.is_some_and(|(_, early)| !early.taken_back)
    }

    /// Whether this stands in for a tab whose program was running here, being
    /// taken back.
    pub(crate) const fn retaking(&self) -> bool {
        self.starting && self.holds_input
    }

    /// How much this pane holds.
    pub(crate) fn held_bytes(&self) -> usize {
        self.held_input.bytes()
    }

    /// When what is held is to be looked at again with no output to wake the
    /// loop: at the end of its wait, or soon once that is over.
    pub(crate) fn held_until(&self) -> Option<Instant> {
        // Nor does a closed pane send any: its exit wakes the loop.
        if self.starting || self.held_input.0.is_empty() || self.is_closed() {
            return None;
        }
        // The jar's answer and its replay wake the loop as they come.
        if self.kitty_answer_pending() || self.paste_waits() {
            return None;
        }
        if let Some((landed, early)) = self.early {
            let needs = Needs::of(&self.held_input.0);
            if early.waits(self.modes.get(), needs, landed.elapsed()) {
                return early.at_most(needs).map(|most| landed + most);
            }
        }
        let stuck = self.stuck.map(|since| since.elapsed()).unwrap_or_default();
        Some(Instant::now() + try_again_in(stuck))
    }

    /// [`Self::carry_held_input`] on the stand-in of a tab taken back while it
    /// may be typed at: from here on it holds what is sent as well (#2535).
    pub fn hold_input(&mut self, earlier: HeldInput) {
        self.carry_held_input(earlier);
        self.holds_input = true;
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
    /// behind what is held, for the program to say how it wants what follows a
    /// `^c`, or on a stand-in for the pane that replaces it. Not once it has
    /// nowhere to go, which sending it says.
    fn holding(&mut self) -> bool {
        self.settle_kitty_answer();
        let waits = self.starting
            || self.kitty_answer_pending()
            || !self.held_input.0.is_empty()
            || self.early_waits();
        waits && !self.left_for_good()
    }

    /// Whether what was typed as the tab started still waits for its program
    /// to say how it wants it, or for the tab to be told that has ended.
    fn early_waits(&self) -> bool {
        self.early.is_some_and(|(landed, early)| {
            let needs = Needs::of(&self.held_input.0);
            self.is_closed() || early.waits(self.modes.get(), needs, landed.elapsed())
        })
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
    /// and sends nothing, as one with [nowhere to send it](Self::left_for_good).
    /// What a full queue refuses stays held, with all that came after it.
    pub(super) fn settle_kitty_answer(&mut self) {
        self.take_kitty_answer();
        if self.starting || self.kitty_answer_pending() || self.paste_waits() || self.early_waits()
        {
            return;
        }
        if self.held_input.0.is_empty() {
            self.held_input = HeldInput::default();
            self.early = None;
            return;
        }
        if self.left_for_good() {
            return;
        }
        let HeldInput(held, refused) = std::mem::take(&mut self.held_input);
        let mut held = held.into_iter().peekable();
        while let Some(next) = held.peek() {
            let sent = match next {
                Held::Key(key) => self.send_key_now(*key),
                Held::Bytes(bytes) => self.send_bytes_now(bytes),
                Held::Paste(text) => self.send_paste_now(text),
                Held::Pipe(bytes) => self.host.write_confirmed_pipe(bytes.clone()),
            };
            match sent {
                Err(e) if queue_full(&e) => {
                    self.stuck.get_or_insert_with(Instant::now);
                    self.held_input = HeldInput(held.collect(), refused);
                    return;
                }
                Err(e) => crate::spyc_debug!("held input not sent: {e:#}"),
                Ok(()) => self.stuck = None,
            }
            held.next();
        }
        (self.early, self.stuck) = (None, None);
    }

    /// Why what was typed while the jar's answer was awaited went by the
    /// program in front, once: for the event log.
    pub const fn take_kitty_note(&mut self) -> Option<String> {
        self.kitty_note.take()
    }
}

/// Whether `key` is `^c`.
fn interrupts(key: crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL
}

/// Whether `e` says that the program's input queue had no room, none of what
/// was sent taken.
fn queue_full(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
}
