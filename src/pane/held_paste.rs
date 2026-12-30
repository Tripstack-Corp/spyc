//! A paste that would run by itself, held until the program asks for paste
//! marks or the user says how it goes (#2635).
//!
//! A shell that has asked for pastes to be marked takes one as text to edit.
//! One that hasn't runs each line as it comes, and a shell still reading its
//! startup file hasn't asked *yet*: the terminal keeps the lines for it, so
//! the marks can't be added once it asks. No answer from a program says that
//! it never will ask, and no wait proves it, so nothing here goes by a clock:
//! the lines go marked once the program asks, or as they are once the user
//! says so by a chord (`app::held_lines`), and until then they wait, with all
//! that is typed or pasted after them.
//!
//! One line with its line end is held as well. A terminal would run it at
//! once, but so would the shell that is up a second later put it on its
//! prompt: held, it does the same whenever it comes, and never runs unread. A
//! paste with no line end runs nothing and goes at once.
//!
//! Only a program that runs what it reads is waited for
//! ([`runs_its_input`]): `cat` never asks and gets its paste at once. Once the
//! program has asked, its pastes go by its mode, on or off, as in any
//! terminal: what a shell runs turns the marks off and reads its own input.
//! What a program in front of the shell asked for says nothing of the shell
//! ([`super::who_asked`]), nor of macOS's own bash, which never asks: that one,
//! at its prompt in front, holds a paste whoever seems to have asked
//! ([`super::silent_shell`]).
//!
//! That is for a paste to come. Lines that wait already go in only while the
//! marks are on, at a prompt that has read all that was typed ahead of them: a
//! shell's first asking can be for such a command, over at once, and lines sent
//! then would go to that command, or be read at the next prompt as typed.
//!
//! A paste can wait for something else, the jar's replay above all, and by then
//! another program is in front. So a held paste remembers who it was pasted at
//! ([`Job`]): it goes as it is only to that one, still in front. Any other holds
//! it as a shell's lines, and so does not knowing who that was: whoever is seen
//! first after it may have come since. Lines pasted at a shell never go to what
//! it runs meanwhile, whatever that asks.
//!
//! Who asked, who was in front, and that the user let the tab's pastes in, goes
//! on to the pane that takes the tab back ([`Knew`]).

use std::fmt;

use super::Pane;
use super::modes::Asking;
use super::pty_host::ProgramEnd;
use super::runs_input::{asks_at_each_prompt, runs_a_shell_here, runs_its_input};
use super::send::Held;
use super::who_asked::WhoAsked;
use crate::proc_group::{Read, Start};

const ENDED: &str = "not pasted: the program ended before it was ready for it";

/// What a pane knows of its program's pastes that the pane taking its place
/// can't read for itself: its jar's snapshot says the mode, not whose it is.
#[derive(Clone, Debug, Default)]
pub(super) struct Knew {
    /// Who has asked for marks.
    who: WhoAsked,
    /// Who was in front as the pane before this one was let go.
    front: Option<Job>,
    /// The user has said to send its pastes as they are.
    allowed: bool,
}

/// A process group that was in front, told from a later one of its number by
/// when its leader started, and on another host by that number alone: what a
/// process of that number here is says nothing of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Job {
    group: u32,
    started: Option<Read>,
}

impl Job {
    /// `None` when its leader has gone or its start can't be read.
    fn of(group: u32) -> Option<Self> {
        let started = start_of_group(group);
        matches!(started.start, Start::At(_)).then_some(Self {
            group,
            started: Some(started),
        })
    }
}

/// What a pane knows of the pastes it may hold.
#[derive(Default)]
pub(super) struct Pastes {
    /// The program runs what it reads.
    guarded: bool,
    knew: Knew,
    /// What was parsed before the next look is a jar's replay.
    replayed: bool,
    /// The group said to be in front as a paste last looked, and whether a shell
    /// that never asks was there. Nothing once marks are asked for again: that shell may
    /// have given way to another.
    silent: Option<(u32, bool)>,
    /// What the user is to be told ([`Pane::take_input_notes`]).
    notes: Vec<String>,
}

impl Pastes {
    /// The lines the tab's own shell was sent with its marks off.
    pub(super) fn own_lines(&self) -> u32 {
        self.knew.who.own_lines()
    }

    /// `lines` lines typed as the tab started were sent to its shell, which had
    /// `earlier` before them ([`Self::own_lines`]).
    pub(super) fn sent_lines_ahead(&mut self, lines: u32, earlier: u32) {
        self.knew.who.sent_lines_ahead(lines, earlier);
    }
}

/// What a pane holds from a program that would run it: the lines pasted, and
/// the keys typed after them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinesHeld {
    pub lines: usize,
    pub keys: usize,
    /// The first is held as too long to be read by the line
    /// (`super::long_line`), not till the program asks for marks.
    pub long: bool,
}

impl LinesHeld {
    /// Whether it is one line and nothing else.
    pub const fn is_one(self) -> bool {
        self.lines == 1 && self.keys == 0
    }

    fn count(&mut self, held: &Held) {
        use crossterm::event::KeyEventKind;
        match held {
            Held::Key(key) => self.keys += usize::from(key.kind != KeyEventKind::Release),
            Held::Paste(text, _) | Held::Lines(text, _) => {
                self.lines += lines_of(text.as_bytes());
            }
            Held::Bytes(bytes) | Held::Pipe(bytes) => {
                // A key sent as its byte, or what a file or a chord sends.
                if bytes.len() > 1 && (self.long || bytes.contains(&b'\n')) {
                    self.lines += lines_of(bytes);
                } else {
                    self.keys += 1;
                }
            }
        }
    }
}

impl fmt::Display for LinesHeld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        write!(f, "{} line{}", self.lines, s(self.lines))?;
        if self.keys > 0 {
            write!(f, " and {} key{}", self.keys, s(self.keys))?;
        }
        Ok(())
    }
}

/// The lines in `text`, however they end; the last may have no end.
fn lines_of(text: &[u8]) -> usize {
    let ends = |(at, byte): (usize, &u8)| match byte {
        b'\n' => true,
        b'\r' => text.get(at + 1) != Some(&b'\n'),
        _ => false,
    };
    let ended = text.iter().enumerate().filter(|line| ends(*line)).count();
    ended + usize::from(!matches!(text.last(), None | Some(b'\n' | b'\r')))
}

#[cfg(not(test))]
use super::kitty::group_alive as group_runs;

/// A test's groups are numbers of its own: all run but those it says have gone.
#[cfg(test)]
fn group_runs(group: u32) -> bool {
    !GONE.with(|gone| gone.borrow().contains(&group))
}

#[cfg(not(test))]
use crate::proc_group::read_of as start_of_group;

/// A test's groups start as it says; any other is a process, read as one.
#[cfg(test)]
fn start_of_group(group: u32) -> Read {
    let said = STARTS.with(|starts| starts.borrow().get(&group).copied());
    said.map_or_else(
        || crate::proc_group::read_of(group),
        |secs| Read {
            start: Start::At(secs),
            exact: crate::proc_group::Exact::NONE,
        },
    )
}

#[cfg(not(test))]
use super::silent_shell::reads_in_front;

/// A test's groups are silent as it says; any other is a process, read as one.
#[cfg(test)]
fn reads_in_front(there: [u32; 2], marks_on: bool) -> bool {
    let group = there[1];
    if STARTS.with(|starts| starts.borrow().contains_key(&group)) {
        SILENT.with(|silent| silent.borrow().contains(&group))
    } else {
        super::silent_shell::reads_in_front(there, marks_on)
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static GONE: std::cell::RefCell<Vec<u32>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// When a test's groups started, each a second of its own.
    pub(super) static STARTS: std::cell::RefCell<std::collections::BTreeMap<u32, u64>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
    /// Which of a test's groups are macOS's bash at its prompt.
    pub(super) static SILENT: std::cell::RefCell<Vec<u32>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

impl Pane {
    /// Note what `command`, just started here or taken back, does with a paste.
    pub(super) fn guard_pastes(&mut self, command: &str) {
        self.pastes.guarded = runs_its_input(command);
        self.pastes.replayed = self.host.adopted();
        let who = &mut self.pastes.knew.who;
        who.runs_a_shell(runs_a_shell_here(command), asks_at_each_prompt(command));
    }

    /// Whether the paste `text` would run by itself, as things are: the marks
    /// are off, or on for another program than the one in front, which isn't let
    /// in without them either, and the user hasn't said to send it.
    pub(super) fn would_run(&self, text: &str) -> bool {
        self.pastes.guarded
            && !self.user_lets_in()
            && !self.takes_a_paste()
            && text.contains(['\n', '\r'])
    }

    fn job(&self, group: u32) -> Option<Job> {
        if self.host.runs_far() {
            let started = None;
            return Some(Job { group, started });
        }
        Job::of(group)
    }

    /// Who is in front now, if the terminal says and it can be told from a later
    /// one.
    fn in_front(&self) -> Option<Job> {
        self.foreground_pgrp().and_then(|group| self.job(group))
    }

    /// Who a paste made now is for: who is in front, or, until the jar has said,
    /// who was as the pane before this one was let go. Still in front once the
    /// jar has, that one was all along.
    pub(super) fn pasted_at(&self) -> Option<Job> {
        match self.foreground_pgrp() {
            Some(group) => self.job(group),
            None => self.pastes.knew.front,
        }
    }

    /// Whether the held paste `text` goes as things are: whom it was pasted at
    /// is still in front and would get it at once. At the tab's own shell that is
    /// not before it has read the lines typed ahead.
    fn paste_may_go(&self, text: &str, at: Option<Job>) -> bool {
        let runs_nothing = !text.contains(['\n', '\r']);
        !self.pastes.guarded
            || self.user_lets_in()
            || runs_nothing
            || (!self.would_run(text)
                && at.is_some()
                && at == self.in_front()
                && !(self.pastes.knew.who.runs_a_line() && self.is_for_the_shell(at)))
    }

    /// Whether who is in front takes a paste as text: at a prompt with its marks
    /// on, or let in without them.
    fn takes_a_paste(&self) -> bool {
        let who = &self.pastes.knew.who;
        (who.lets_in() || (self.bracketed_paste_enabled() && who.at_its_prompt()))
            && !self.is_silent()
    }

    /// Whether who is in front was found to be a shell that never asks for
    /// marks: those that are on are another's.
    fn is_silent(&self) -> bool {
        (self.pastes.silent)
            .is_some_and(|(group, never)| never && self.foreground_pgrp() == Some(group))
    }

    /// Look who is in front, for a paste made now. A program on another host
    /// can't be looked at from here.
    pub(super) fn look_for_a_silent_shell(&mut self) {
        let front =
            (self.foreground_pgrp()).filter(|_| self.pastes.guarded && !self.host.runs_far());
        // Marks another group left on are none of what is in front.
        let on = self.bracketed_paste_enabled() && self.pastes.knew.who.marks_are_its_own();
        let program = self.host.program_group();
        self.pastes.silent = front.map(|group| {
            let there = [program.unwrap_or(group), group];
            (group, reads_in_front(there, on))
        });
    }

    /// The same for a paste held, once for each group in front and each asking.
    pub(super) fn look_again_for_what_is_held(&mut self) {
        let looked = self.pastes.silent.map(|(group, _)| group);
        if self.holds_a_paste() && (looked.is_none() || looked != self.foreground_pgrp()) {
            self.look_for_a_silent_shell();
        }
    }

    /// Whether the user has said to send this program's pastes as they are.
    pub(super) const fn user_lets_in(&self) -> bool {
        self.pastes.knew.allowed
    }

    /// Note who is in front and what was asked for since the last look. Not
    /// before the replay is read: it is told of now, not of what is replayed.
    pub(super) fn look_who_asked(&mut self) {
        if !self.pastes.guarded || self.starting {
            return;
        }
        if !self.host.replay_ended() {
            self.pastes.replayed = true;
            return;
        }
        // The marks first: the jar names who is in front ahead of what that
        // program printed, so what is read next is as new as they are.
        let (mut askings, on) = self.modes.take_askings();
        let seen @ (program, front) = (self.host.program_group(), self.foreground_pgrp());
        // Whether a group on another host still runs can't be asked: one out of sight
        // counts as gone, so what it asked for lets nothing in.
        let far = self.host.runs_far();
        let runs = |group| {
            if far {
                program == Some(group) || front == Some(group)
            } else {
                group_runs(group)
            }
        };
        let pastes = &mut self.pastes;
        if !askings.is_empty() {
            pastes.silent = None;
        }
        // What a jar replays says that the marks are on, not who asks now.
        if std::mem::take(&mut pastes.replayed) {
            let asked = !askings.is_empty() && !pastes.knew.who.knows_whose_marks();
            askings = Vec::from_iter(asked.then_some(Asking {
                group: None,
                times: 1,
                at_once: false,
            }));
        }
        pastes.knew.who.look(seen, (&askings, on), runs);
    }

    /// `bytes` are about to be sent: with the marks on, that says who asked, and
    /// with them off a line typed ahead of the prompt.
    pub(super) fn note_sent(&mut self, bytes: &[u8]) {
        self.note_line(bytes);
        if !self.pastes.guarded || self.pastes.knew.who.lets_in() {
            return;
        }
        self.look_who_asked();
        let ends = bytes.iter().filter(|b| matches!(b, b'\r' | b'\n'));
        let lines = u32::try_from(ends.count()).unwrap_or(u32::MAX);
        let (front, on) = (self.foreground_pgrp(), self.bracketed_paste_enabled());
        self.pastes.knew.who.sent(front, lines, on);
    }

    /// Whether a paste is marked as it goes: the marks are on, and not left on
    /// by another program than the one in front.
    pub(super) fn marks_a_paste(&self) -> bool {
        let who = &self.pastes.knew.who;
        self.bracketed_paste_enabled()
            && (who.marks_are_its_own() || who.lets_in())
            && !self.is_silent()
    }

    /// What this pane knows for the pane that takes its place.
    pub(super) fn knew(&mut self) -> Knew {
        self.look_who_asked();
        self.pastes.knew.front = self.pasted_at();
        self.pastes.knew.clone()
    }

    /// Take over what the pane this one replaces knew: the program is the same.
    pub(super) fn know(&mut self, earlier: Knew) {
        self.pastes.knew.who.take_over(earlier.who);
        self.pastes.knew.front = earlier.front.or(self.pastes.knew.front);
        self.pastes.knew.allowed |= earlier.allowed;
    }

    /// Whether lines that waited go in now: the marks are on, for the shell the
    /// lines were pasted at rather than what was typed ahead of them or what it
    /// ran since.
    fn lines_may_go(&self, at: Option<Job>) -> bool {
        let who = &self.pastes.knew.who;
        self.bracketed_paste_enabled()
            && who.at_its_prompt()
            && !who.was_typed_ahead()
            && !who.runs_a_line()
            && !who.is_behind_another(at.map(|job| job.group))
            && !self.is_silent()
    }

    /// Whether the program runs what it reads and the user hasn't said to send
    /// it that at once.
    pub(super) const fn holds_what_runs(&self) -> bool {
        self.pastes.guarded && !self.user_lets_in()
    }

    /// Whether what was pasted at `at` is for the tab's own shell, or for what
    /// that runs in its startup files.
    pub(super) fn is_for_the_shell(&self, at: Option<Job>) -> bool {
        at.is_none_or(|at| Some(at.group) == self.host.program_group()) || self.shell_still_starts()
    }

    pub(super) fn shell_still_starts(&self) -> bool {
        self.pastes.knew.who.shell_still_starts()
    }

    /// Whether `held` waits for the shell or for the user, however long that
    /// takes: for marks, or till a long line isn't cut.
    pub(super) fn waits_for_the_shell(&self, held: &Held) -> bool {
        self.waits_for_marks(held) || self.waits_for_the_line(held)
    }

    /// Whether `held` is a paste that waits for marks.
    pub(super) fn waits_for_marks(&self, held: &Held) -> bool {
        match held {
            Held::Paste(text, at) => !self.paste_may_go(text, *at),
            Held::Lines(_, at) => !self.user_lets_in() && !self.lines_may_go(*at),
            _ => false,
        }
    }

    /// Have each paste held for another reason that would run now, or that was
    /// for another program, wait for the marks to be on, whoever asks for them
    /// meanwhile.
    pub(super) fn keep_what_would_run(&mut self) {
        let mut all = std::mem::take(&mut self.held_input.held);
        for held in all.iter_mut() {
            if let Held::Paste(text, at) = held
                && !self.paste_may_go(text, *at)
            {
                *held = Held::Lines(std::mem::take(text), *at);
            }
        }
        self.held_input.held = all;
    }

    /// Say that input held couldn't be sent, `e` saying why.
    pub(super) fn say_not_sent(&mut self, e: &anyhow::Error) {
        self.note_input(format!("what was held for the program wasn't sent: {e:#}"));
    }

    /// Have the user told `said`, of what was typed or pasted here.
    pub(super) fn note_input(&mut self, said: String) {
        self.pastes.notes.push(said);
    }

    /// Where what waits for the shell or the user starts among what is held.
    fn first_waiting(&self) -> Option<usize> {
        if self.starting || self.host.closed || !self.host.replay_ended() || self.resuming() {
            return None;
        }
        (self.held_input.held.iter()).position(|h| self.waits_for_the_shell(h))
    }

    /// The lines held until the program asks for marks or takes a long one, and
    /// all that is held behind them.
    pub fn lines_held(&self) -> Option<LinesHeld> {
        let from = self.first_waiting()?;
        let first = self.held_input.held.iter().nth(from)?;
        let mut all = LinesHeld {
            lines: 0,
            keys: 0,
            long: !self.waits_for_marks(first),
        };
        for held in self.held_input.held.iter().skip(from) {
            all.count(held);
        }
        Some(all)
    }

    /// Whether this pane holds a paste its program hasn't been sent.
    pub fn holds_a_paste(&self) -> bool {
        (self.held_input.held.iter()).any(|h| matches!(h, Held::Paste(..) | Held::Lines(..)))
    }

    /// Send the lines held as they are, and this program's pastes from now on:
    /// what was sent, if any were held.
    pub fn send_held_lines(&mut self) -> Option<LinesHeld> {
        let held = self.lines_held()?;
        self.pastes.knew.allowed = true;
        // Said by the user, so what the program asks for waits no more.
        self.early = None;
        self.settle_kitty_answer();
        Some(held)
    }

    /// Forget the lines held, and what was typed after them: what was dropped,
    /// if any were held.
    pub fn drop_held_lines(&mut self) -> Option<LinesHeld> {
        let held = self.lines_held()?;
        let from = self.first_waiting()?;
        self.held_input.held.truncate(from);
        // The text that typing stopped in went with them.
        self.held_input.stopped = None;
        Some(held)
    }

    /// A paste whose program has ended goes nowhere: say so.
    pub(super) fn drop_pastes_of_the_ended(&mut self) {
        let ended = (self.exit_status())
            .is_some_and(|status| !matches!(ProgramEnd::of(status), ProgramEnd::Lost(_)));
        let from = (self.held_input.held.iter()).position(|h| self.waits_for_the_shell(h));
        if let Some(from) = from.filter(|_| ended) {
            self.held_input.held.truncate(from);
            self.pastes.notes.push(ENDED.into());
        }
    }

    /// What became of input that never reached the program, since last asked:
    /// each a sentence for the user.
    pub fn take_input_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pastes.notes)
    }
}

#[cfg(test)]
mod tests {
    use super::{Held, Job, LinesHeld, lines_of};
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

    /// A process is itself, whenever it is read, and one that has gone is
    /// nobody, so never the same as another.
    #[test]
    fn a_job_is_told_by_its_leaders_start() {
        let me = Job::of(std::process::id());
        assert!(me.is_some());
        assert_eq!(me, Job::of(std::process::id()));
        assert_ne!(me, Job::of(std::os::unix::process::parent_id()));
        assert_eq!(Job::of(u32::MAX), None);
    }

    #[test]
    fn lines_are_counted_however_they_end() {
        for (text, lines) in [
            ("ls\n", 1),
            ("one\ntwo", 2),
            ("one\r\ntwo\r\n", 2),
            ("one\rtwo\r", 2),
            ("one\n\ntwo", 3),
            ("", 0),
        ] {
            assert_eq!(lines_of(text.as_bytes()), lines, "{text:?}");
        }
    }

    /// A key counts once, pressed and let go; what a file sends counts by its
    /// lines.
    #[test]
    fn what_is_held_is_counted_as_the_user_made_it() {
        let key = |kind| {
            Held::Key(KeyEvent::new_with_kind(
                KeyCode::Char('k'),
                KeyModifiers::NONE,
                kind,
            ))
        };
        let lines = |lines, keys| LinesHeld {
            lines,
            keys,
            long: false,
        };
        let mut all = LinesHeld::default();
        for held in [
            Held::Paste("one\ntwo\n".into(), None),
            key(KeyEventKind::Press),
            key(KeyEventKind::Release),
            Held::Bytes(b"\n".to_vec()),
            Held::Bytes(b"a file\nof two lines".to_vec()),
        ] {
            all.count(&held);
        }
        assert_eq!(all.to_string(), "4 lines and 2 keys");
        assert_eq!(lines(1, 0).to_string(), "1 line");
        assert_eq!(lines(1, 1).to_string(), "1 line and 1 key");
    }
}
