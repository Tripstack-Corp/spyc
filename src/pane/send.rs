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
//! marks runs its lines (#2607). In a shell that hasn't asked for marks yet it
//! waits for the shell to, or for the user to say how it goes (#2635,
//! [`super::held_paste`]), however long that takes.
//!
//! A tab that is starting holds what is typed the same way, for the program it
//! is to run, and hands it to the pane that lands, where it waits until the
//! program has said how it wants its input ([`super::early`]). There a `^c`
//! drops what was held before it, as in a terminal's line, and goes on; not in
//! a pane that says it holds lines, which only their two chords settle.
//!
//! What waits has a most, here and in the input's own queue. A paste or a
//! report past it is refused whole. A key past it is where typing stops
//! ([`Pane::stop_typing`]): with the keys after it dropped only till there is
//! room, a program would read a text with a hole in it, and a shell run that.
//! Nothing says when the text is over, so `^c` starts the typing again, which
//! also clears the line that was cut.

use super::early::{Early, Landed, Needs, try_again_in};
use super::held_paste::{Job, Knew};
use super::held_queue::{HeldQueue, Text};
use super::{Pane, input, preview_bytes};
use std::time::Instant;

/// The most a tab that is starting holds: far more than anyone types ahead, and
/// well under what a program's input queue takes at once.
const HELD_MOST: usize = 1 << 20;

/// What a tab holds: one starting, or taken back while its jar's answer is
/// awaited, or any behind a paste that waits.
pub(super) enum Held {
    Key(crossterm::event::KeyEvent),
    Bytes(Vec<u8>),
    /// A paste's text, marked by the program's mode as it goes, and who it was
    /// pasted at, if known.
    Paste(Text, Option<Job>),
    /// The same of a text that would run by itself: it goes once the marks are
    /// on.
    Lines(Text, Option<Job>),
    /// A confirmed file-pipe's payload.
    Pipe(Vec<u8>),
}

/// What a pane holds for its jar's answer, in the order it came. A tab taken
/// back again while it holds some hands it on to the pane that replaces it
/// ([`Pane::take_held_input`], [`Pane::carry_held_input`]).
#[derive(Default)]
pub struct HeldInput {
    pub(super) held: HeldQueue,
    pub(super) knew: Knew,
    /// The wait of what was typed as the tab started, if some of it is left.
    early: Option<(Instant, Early)>,
    /// Some was refused past [`HELD_MOST`]: nothing typed after that is held
    /// either, or it would go without what came before it.
    refused: bool,
    /// Typing stopped at a key past the most that waits, behind so many bytes.
    pub(super) stopped: Option<usize>,
}

impl Held {
    /// How much was typed, a key as one byte.
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Key(_) => 1,
            Self::Bytes(bytes) | Self::Pipe(bytes) => bytes.len(),
            Self::Paste(text, _) | Self::Lines(text, _) => text.len(),
        }
    }
}

impl HeldInput {
    /// How much was typed, a key as one byte.
    pub(crate) const fn bytes(&self) -> usize {
        self.held.bytes()
    }
}

impl Pane {
    /// Forward a crossterm key to the child as ANSI bytes; held, in order,
    /// while a taken-back tab awaits its jar's answer or the tab's program is
    /// yet to say how it wants its keys. That program had no key's press yet, so
    /// a release is dropped.
    pub fn send_key(&mut self, key: crossterm::event::KeyEvent) -> anyhow::Result<()> {
        if self.held_input.stopped.is_some() {
            if key.kind == crossterm::event::KeyEventKind::Release {
                return Ok(());
            }
            if interrupts(key) {
                self.held_input.stopped = None;
            }
        }
        self.goes_on()?;
        let held = Held::Key(key);
        if self.holds_for_its_start() {
            if key.kind == crossterm::event::KeyEventKind::Release {
                return Ok(());
            }
            self.settle_kitty_answer();
            if interrupts(key) && self.lines_held().is_none() {
                self.held_input = HeldInput::default();
                // A program that runs is interrupted now, not once it has
                // asked for something; but it would clear a line being typed.
                if !self.starting && !self.resuming() {
                    return self.send_key_now(key);
                }
            }
        }
        if self.holding(&held) {
            return self.hold(held);
        }
        self.send_key_now(key).map_err(|e| {
            if queue_full(&e) {
                self.stop_typing(self.host.input_queued())
            } else {
                e
            }
        })
    }

    /// Typing stops here, `behind` so many bytes that wait: the error that says
    /// so.
    pub(super) fn stop_typing(&mut self, behind: usize) -> anyhow::Error {
        self.held_input.stopped = Some(behind);
        self.typing_stopped(behind)
    }

    fn typing_stopped(&self, behind: usize) -> anyhow::Error {
        let behind = if behind < 1 << 20 {
            super::jar::bytes_of(behind)
        } else {
            format!("{:.1} MiB", behind as f64 / f64::from(1 << 20))
        };
        let why = if self.host.input_queued() > 0 {
            super::pty_host::NOT_SENT
        } else {
            "input was not sent"
        };
        // Behind lines that are held, a `^c` waits as well.
        let again = if self.lines_held().is_some() {
            "^a Del drops that and"
        } else {
            "^c"
        };
        anyhow::anyhow!("{why}: {behind} still unread, so typing is paused; {again} resumes it")
    }

    /// Fail once typing has stopped, for all that comes after.
    fn goes_on(&self) -> anyhow::Result<()> {
        self.held_input
            .stopped
            .map_or(Ok(()), |behind| Err(self.typing_stopped(behind)))
    }

    /// Write arbitrary bytes to the child (e.g. paste, or send-selection);
    /// held, in order, while a taken-back tab awaits its jar's answer.
    pub fn send_bytes(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        self.goes_on()?;
        let held = Held::Bytes(bytes.to_vec());
        if self.holding(&held) {
            return self.hold(held);
        }
        self.send_bytes_now(bytes).map_err(|e| {
            // One byte is a key: a chord's own, or an `Esc`.
            if bytes.len() == 1 && queue_full(&e) {
                self.stop_typing(self.host.input_queued())
            } else {
                e
            }
        })
    }

    /// Paste `text`, in bracketed-paste markers when the child has the mode on;
    /// held, in order, while a taken-back tab awaits its jar's answer or has
    /// yet to read the replay that says the mode, or while its lines would run
    /// by themselves.
    pub fn send_paste(&mut self, text: &str) -> anyhow::Result<()> {
        self.goes_on()?;
        self.look_who_asked();
        self.look_for_a_silent_shell();
        let replayed = self.host.replay_ended();
        let at = self.pasted_at();
        if replayed && self.would_run(text) {
            return self.hold(Held::Lines(text.into(), at));
        }
        let held = Held::Paste(text.into(), at);
        if self.holding(&held) || !replayed {
            return self.hold(held);
        }
        self.send_paste_now(text, self.marks_a_paste())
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
        self.goes_on()?;
        let held = Held::Pipe(bytes);
        if self.holding(&held) {
            return self.hold(held);
        }
        self.send_held(&held)
    }

    /// Hold `input` behind what is held, unless that is too much for a program
    /// that has yet to start.
    fn hold(&mut self, input: Held) -> anyhow::Result<()> {
        let much = self.held_input.refused || self.held_input.bytes() + input.len() > HELD_MOST;
        if much && self.holds_for_its_start() {
            if matches!(input, Held::Key(_)) && !self.held_input.refused {
                return Err(self.stop_typing(self.held_input.bytes()));
            }
            self.held_input.refused = true;
            anyhow::bail!(
                "this wasn't sent: only {} MiB can wait for the program. Typing is ignored until it \
                 has read that",
                HELD_MOST >> 20
            );
        }
        self.held_input.held.push_back(input);
        Ok(())
    }

    /// Type `bytes` ahead of what is held: spyc's own `/resume`, which that
    /// waits for ([`Self::set_resuming`]).
    pub fn send_ahead(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        self.send_bytes_now(bytes)
    }

    /// What this pane holds for its jar's answer, taken: for the pane that
    /// takes its place when its tab is taken back again.
    pub fn take_held_input(&mut self) -> HeldInput {
        let knew = self.knew();
        HeldInput {
            knew,
            early: self.early.take(),
            ..std::mem::take(&mut self.held_input)
        }
    }

    /// What this pane's jar never took, its connection ended (#2535), then what
    /// the pane holds: for the pane that takes its jar back.
    pub fn take_undelivered_input(&mut self) -> HeldInput {
        let mut all = self.take_held_input();
        for unsent in self.host.take_unsent_input().into_iter().rev() {
            all.held.push_front(Held::Bytes(unsent));
        }
        all
    }

    /// Whether what this pane holds has nowhere left to go: its jar or program
    /// has ended, and why is known. A tab whose lease lapsed, or whose link to
    /// another host dropped, is taken back, and what it holds goes on to the pane
    /// that takes its place.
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
    pub(crate) fn holds_input(&self) -> bool {
        !self.held_input.held.is_empty()
    }

    /// Whether a key sent now would wait here.
    pub(crate) fn would_hold_a_key(&self) -> bool {
        self.starting || self.early.is_some() || self.holds_input()
    }

    /// The bytes [`Self::undelivered_input`] counts, when the user wasn't told
    /// of that many as the tab was to move; told by this.
    pub(crate) fn undelivered_unsaid(&self) -> Option<usize> {
        let bytes = self.undelivered_input();
        self.host.tell_undelivered(bytes).then_some(bytes)
    }

    /// Hold `earlier`, what the pane this one replaces held, ahead of what
    /// this one holds, and send it as this pane's own once nothing is awaited:
    /// what waited for the program to say how it wants it goes on waiting.
    pub fn carry_held_input(&mut self, earlier: HeldInput) {
        self.know(earlier.knew);
        let later = std::mem::replace(&mut self.held_input.held, earlier.held);
        self.held_input.held.append(later);
        self.held_input.refused |= earlier.refused;
        self.held_input.stopped = earlier.stopped.or(self.held_input.stopped);
        self.early = earlier.early.or(self.early);
    }

    /// Take `held`, typed as the tab started, for the program this pane runs:
    /// it goes once that says how it wants its input ([`super::early`]).
    pub fn take_early(&mut self, held: HeldInput, of: Landed) {
        if held.held.is_empty() {
            return;
        }
        self.carry_held_input(held);
        self.early = Some((Instant::now(), Early::new(of, self.adopted())));
    }

    /// Whether the tab's `/resume` is still to be typed, ahead of what it holds.
    pub(crate) fn set_resuming(&mut self, resuming: bool) {
        if let Some((_, early)) = &mut self.early {
            early.resuming = resuming;
        } else if resuming && self.holds_input() {
            let of = Landed {
                agent: true,
                resuming,
            };
            // It waits for that alone: the program runs.
            self.early = Some((Instant::now(), Early::new(of, true)));
        }
    }

    /// The wait for a program to say how it wants what was typed early is over.
    #[cfg(test)]
    pub(crate) fn early_wait_ends(&mut self) {
        if !self.resuming() {
            self.early = None;
        }
    }

    /// When what is held for the program's terminal goes at the latest.
    #[cfg(test)]
    pub(crate) fn long_wait_ends(&self) -> Option<Instant> {
        let (landed, early) = self.early?;
        let needs = Needs::default().and_raw(true);
        early.at_most(needs).map(|most| landed + most)
    }

    /// This tab landed `by` earlier than it did.
    #[cfg(test)]
    pub(crate) fn landed_earlier(&mut self, by: std::time::Duration) {
        if let Some((landed, _)) = &mut self.early {
            *landed = landed.checked_sub(by).expect("a time before");
        }
    }

    /// Whether what is held was typed before the program ran.
    pub(super) const fn holds_early(&self) -> bool {
        self.early.is_some()
    }

    /// Whether what is held waits for the tab's `/resume`.
    pub(super) fn resuming(&self) -> bool {
        self.early.is_some_and(|(_, early)| early.resuming)
    }

    /// How much of what was typed as the tab started its program never had, it
    /// having ended or gone out of reach: once.
    pub(crate) fn take_never_read(&mut self) -> Option<usize> {
        if self.early.is_none() || !self.left_for_good() {
            return None;
        }
        self.early = None;
        let bytes = self.held_input.bytes();
        self.held_input = HeldInput::default();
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
    pub(crate) const fn held_bytes(&self) -> usize {
        self.held_input.bytes()
    }

    /// When what is held is to be looked at again with no output to wake the
    /// loop: at the end of its wait, or soon once that is over. Never for lines
    /// that wait for their shell or a chord, which may be for good.
    pub(crate) fn held_until(&self) -> Option<Instant> {
        // Nor does a closed pane send any: its exit wakes the loop.
        if self.starting || self.is_closed() {
            return None;
        }
        // The jar's answer and its replay wake the loop as they come.
        if self.kitty_answer_pending() || self.paste_waits() {
            return None;
        }
        let next = self.held_input.held.front()?;
        if self.waits_for_the_shell(next) {
            return None;
        }
        if self.early_waits(next) {
            let (landed, early) = self.early?;
            let looked = early.looks_again(self.needs(next), landed.elapsed());
            return looked.map(|after| landed + after);
        }
        let stuck = self.stuck.map_or_default(|since| since.elapsed());
        Some(Instant::now() + try_again_in(stuck))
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
            self.say_if_a_key_cuts(&bytes);
            self.note_sent(&bytes);
            self.host.write_all(&bytes)?;
        }
        Ok(())
    }

    /// [`Self::send_paste`], now, marked or not.
    fn send_paste_now(&mut self, text: &str, marked: bool) -> anyhow::Result<()> {
        let bytes = super::paste::paste_bytes_for_pane(text, marked);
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
        self.say_if_cut(bytes);
        self.note_sent(bytes);
        self.host.write_all(bytes)
    }

    /// Whether input waits: for the jar's answer, taken first if it has come,
    /// behind what is held, for the program to say how it wants what follows a
    /// `^c`, or on a stand-in for the pane that replaces it. Not once it has
    /// nowhere to go, which sending it says.
    fn holding(&mut self, new: &Held) -> bool {
        self.settle_kitty_answer();
        self.look_at_the_line(Some(new));
        let waits = self.starting
            || self.kitty_answer_pending()
            || !self.held_input.held.is_empty()
            || self.early_waits(new)
            || self.waits_for_the_line(new);
        waits && !self.left_for_good()
    }

    /// Whether `held`, in a tab that was typed into as it started, still waits
    /// for its program to say how it wants it, or for the tab to be told that
    /// has ended.
    fn early_waits(&self, held: &Held) -> bool {
        self.early.is_some_and(|(landed, early)| {
            self.is_closed() || early.waits(self.modes.get(), self.needs(held), landed.elapsed())
        })
    }

    fn needs(&self, held: &Held) -> Needs {
        Needs::of(held).and_raw(self.line.cuts_early())
    }

    /// Whether a paste is held that the replay, not yet read, says how to send.
    fn paste_waits(&self) -> bool {
        !self.host.replay_ended() && self.holds_a_paste()
    }

    /// Take the jar's answer if it has come, or drop it once moot, and with
    /// none awaited, nor a paste's replay, send what was held, in the order it
    /// came, up to a paste that waits for marks or what the program is yet to
    /// say how it wants. A stand-in holds what it was handed for the pane that
    /// replaces it, and sends nothing, as one with
    /// [nowhere to send it](Self::left_for_good). What a full queue refuses
    /// stays held, with all that came after it.
    pub(super) fn settle_kitty_answer(&mut self) {
        self.take_kitty_answer();
        if self.starting || self.kitty_answer_pending() || self.paste_waits() {
            return;
        }
        self.look_who_asked();
        self.look_again_for_what_is_held();
        self.look_at_the_line(None);
        self.keep_what_would_run();
        if self.left_for_good() && self.early.is_some() {
            return; // [`Self::take_never_read`] says it.
        }
        self.drop_pastes_of_the_ended();
        if self.left_for_good() {
            return;
        }
        while let Some(next) = self.held_input.held.front() {
            if self.waits_for_the_shell(next) || self.early_waits(next) {
                return;
            }
            let Some(next) = self.held_input.held.pop_front() else {
                return;
            };
            let earlier = self.pastes.own_lines();
            self.say_if_cuts_early(&next);
            match self.send_held(&next) {
                Err(e) if queue_full(&e) => {
                    self.stuck.get_or_insert_with(Instant::now);
                    self.held_input.held.push_front(next);
                    return;
                }
                Err(e) => self.say_not_sent(&e),
                Ok(()) => {
                    self.stuck = None;
                    if self.early.is_some() {
                        self.pastes.sent_lines_ahead(prompts_for(&next), earlier);
                    }
                    self.look_at_the_next_line();
                }
            }
        }
        self.held_input.refused = false;
        // What follows a `^c` may still have to wait.
        if self.early.is_some_and(|(landed, early)| {
            !early.waits(self.modes.get(), Needs::default(), landed.elapsed())
        }) {
            self.early = None;
        }
        self.stuck = None;
    }

    /// Send `held`, now.
    fn send_held(&mut self, held: &Held) -> anyhow::Result<()> {
        match held {
            Held::Key(key) => self.send_key_now(*key),
            Held::Bytes(bytes) => self.send_bytes_now(bytes),
            Held::Paste(text, _) => self.send_paste_now(text, self.marks_a_paste()),
            // The marks were on just now, or the user sends them as the
            // mode has it: a mode read again could be off by now.
            Held::Lines(text, _) => {
                let marked = !self.user_lets_in() || self.marks_a_paste();
                self.send_paste_now(text, marked)
            }
            Held::Pipe(bytes) => self.host.write_confirmed_pipe(bytes.clone()),
        }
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

/// How often `held` has a shell come to a new prompt: for each line it ends and
/// for a `^c`.
fn prompts_for(held: &Held) -> u32 {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
    match held {
        Held::Key(key) => {
            let ends = match key.code {
                KeyCode::Enter => true,
                KeyCode::Char('c' | 'j' | 'm') => key.modifiers == KeyModifiers::CONTROL,
                _ => false,
            };
            u32::from(ends && key.kind != KeyEventKind::Release)
        }
        Held::Bytes(bytes) | Held::Pipe(bytes) => {
            let ends = bytes.iter().filter(|b| matches!(b, b'\r' | b'\n'));
            u32::try_from(ends.count()).unwrap_or(u32::MAX)
        }
        Held::Paste(..) | Held::Lines(..) => 0,
    }
}

/// Whether `e` says that the program's input queue had no room, none of what
/// was sent taken.
fn queue_full(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
}
