//! The letter that answered the question whether to connect an agent, still
//! held down. The question goes at its press, and what the terminal sends while
//! the key stays down would reach the agent, or answer the next question.
//!
//! A terminal with the kitty protocol is asked to report repeats and releases
//! while the question is up and while the hold lasts
//! ([`App::key_releases_wanted`]): a repeat says that it is one, and the
//! release ends the hold. Any other sends a repeat as one more press, and its
//! timing says no more than that it may be one. Such a press goes to where text
//! is typed, the agent's prompt above all: a letter too many there is seen and
//! deleted, and a typed one that is dropped isn't missed (#2796). Anywhere else
//! it would act, so there it is dropped: it answers no question of spyc's, nor
//! an agent's that spyc knows of, and is no key of the file list's.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::app::{App, Mode, Prompt, PromptKind, route};

/// The longest a held key is taken to wait for its first repeat, past the
/// 660 ms of the slowest usual setting, X's.
const FIRST_REPEAT: Duration = Duration::from_millis(700);
/// And for each one after.
const NEXT_REPEAT: Duration = Duration::from_millis(150);

/// See the module's doc.
#[derive(Clone, Copy, Debug)]
pub struct HeldAnswer {
    /// In lower case: `Shift` may be let go first.
    letter: char,
    /// How soon after the last press the next one is a repeat.
    within: Duration,
}

/// `key`'s letter in lower case, unless a modifier but `Shift` makes it a chord.
const fn letter(key: KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char(c) if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
            Some(c.to_ascii_lowercase())
        }
        _ => None,
    }
}

impl HeldAnswer {
    /// `key` answered.
    fn pressed(key: KeyEvent) -> Option<Self> {
        letter(key).map(|letter| Self {
            letter,
            within: FIRST_REPEAT,
        })
    }

    /// Whether `key`, come `after` the last press, is the answer's still held.
    fn repeats(&mut self, key: KeyEvent, after: Duration) -> bool {
        let soon = after < self.within;
        self.within = NEXT_REPEAT;
        letter(key) == Some(self.letter) && (key.kind == KeyEventKind::Repeat || soon)
    }
}

impl App {
    pub(in crate::app) const fn asks_to_connect(&self) -> bool {
        matches!(
            self.state.mode,
            Mode::Prompting(Prompt {
                kind: PromptKind::HookConsent { .. },
                ..
            })
        )
    }

    /// `key` answered the question whether to connect an agent.
    pub(super) fn hold_answer(&mut self, key: KeyEvent) {
        let held = HeldAnswer::pressed(key);
        self.view.held_answer = held.map(|held| (held, Instant::now()));
    }

    /// Whether `key` is that answer's, still held, and goes nowhere: a repeat, or
    /// a press that may be one and would act. Any other key ends the hold.
    pub(super) fn answer_still_held(&mut self, key: KeyEvent) -> bool {
        let held = self.view.held_answer.take();
        self.view.held_answer = held.and_then(|(mut held, last)| {
            let still = held.repeats(key, last.elapsed());
            still.then(|| (held, Instant::now()))
        });
        self.view.held_answer.is_some()
            && (key.kind == KeyEventKind::Repeat || !self.would_type(key))
    }

    /// Whether `key`, a letter, would be text where it goes, and answer nothing.
    fn would_type(&self, key: KeyEvent) -> bool {
        match route::route_input(self.route_snapshot(), route::InputKind::Key(key)) {
            route::InputSink::BottomPane => {
                let tabs = self.runtime.project().pane_tabs.as_ref();
                let says = tabs.and_then(|tabs| tabs.active_info().said_activity());
                says != Some(crate::pane::AgentActivity::Blocked)
            }
            route::InputSink::Prompt => matches!(
                &self.state.mode,
                Mode::Prompting(prompt) if !Self::answers_on_one_key(&prompt.kind)
            ),
            _ => false,
        }
    }

    /// Whether `key`, let go, is that answer's, which ends the hold.
    pub(in crate::app) fn held_answer_let_go(&mut self, key: KeyEvent) -> bool {
        let held = self.view.held_answer;
        let its = held.is_some_and(|(held, _)| letter(key) == Some(held.letter));
        if its {
            self.view.held_answer = None;
        }
        its
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRESS: KeyEvent = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Of a terminal that sends a held key as presses: the first within the
    /// wait for a repeat, then each close on the last.
    #[test]
    fn presses_are_the_held_key_while_they_come_as_repeats_do() {
        let mut held = HeldAnswer::pressed(PRESS).unwrap();
        for after in [660, 33, 33, 140] {
            assert!(held.repeats(PRESS, ms(after)), "{after} ms");
        }
        assert!(!held.repeats(PRESS, ms(230)), "typed after a pause");
        let mut held = HeldAnswer::pressed(PRESS).unwrap();
        assert!(!held.repeats(PRESS, ms(800)), "typed, not held");
        let shifted = KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT);
        let mut held = HeldAnswer::pressed(shifted).unwrap();
        assert!(held.repeats(PRESS, ms(400)), "Shift let go first");
        let chord = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
        assert!(!held.repeats(chord, ms(10)));
    }

    /// One that says it is a repeat is one, however late.
    #[test]
    fn a_reported_repeat_is_one_however_late() {
        let mut held = HeldAnswer::pressed(PRESS).unwrap();
        let repeat = KeyEvent {
            kind: KeyEventKind::Repeat,
            ..PRESS
        };
        assert!(held.repeats(repeat, ms(9000)));
        assert!(held.repeats(repeat, ms(9000)));
    }
}
