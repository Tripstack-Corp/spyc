//! Every order of a few calls that ask, of their lines and hooks and of the
//! user's keys, against what each order makes of the dot with the strip off.
//! A question that waits and is red there must be red here. No hook says it is
//! a subagent's, as an older Claude Code's don't.

use std::collections::{HashSet, VecDeque};

use super::*;

/// Who may ask: a call of the main agent or a subagent's, and what it does.
#[derive(Clone, Copy, Debug)]
struct Asker {
    main: bool,
    does: &'static str,
}

const fn main_agent(does: &'static str) -> Asker {
    Asker { main: true, does }
}
const fn subagent(does: &'static str) -> Asker {
    Asker { main: false, does }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    Made(usize),
    Went(usize, CallState),
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    NotYet,
    Asks,
    Over,
}

#[derive(Clone, Copy, Debug)]
enum Key {
    Allow,
    Say,
    Refuse,
    Enter,
}

#[derive(Clone, Debug)]
struct World {
    at: Vec<At>,
    /// The questions on the screen, the first in front.
    screen: VecDeque<usize>,
    /// Hooks that run and haven't landed.
    hooks: Vec<usize>,
    landed: Vec<usize>,
    file: Vec<Line>,
    read: usize,
    /// The tab is in view, so its file is followed.
    seen: bool,
    looks: u32,
    questions: Questions,
    red: bool,
    red_with_strip_off: bool,
}

struct Play<'a> {
    askers: &'a [Asker],
    keys: &'a [Key],
    /// The first read starts at this line.
    from: usize,
    looks: u32,
    been: HashSet<String>,
    red_for_nobody: usize,
}

fn at() -> Timestamp {
    Timestamp::UNIX_EPOCH
}

const fn only(main: &TurnFacts) -> Followed<'_> {
    Followed {
        main,
        subagents: &[],
    }
}

impl Play<'_> {
    fn hash(&self, n: usize) -> Option<CallHash> {
        CallHash::of("Bash", serde_json::json!({"command": self.askers[n].does}))
    }

    fn facts(&self, world: &World) -> TurnFacts {
        let mut facts = TurnFacts::default();
        facts.began("p".into(), at());
        for line in world.file.iter().take(world.read).skip(self.from) {
            match *line {
                Line::Made(n) => facts.call_made(n.to_string(), "Bash", self.hash(n), at()),
                Line::Went(n, state) => facts.call_went_on(&n.to_string(), state, at()),
                Line::Interrupted => facts.interrupted("p".into(), at()),
            }
        }
        facts
    }

    /// As `session_file::hear` does.
    fn hear(&self, world: &mut World) {
        if !world.red {
            world.questions.settle();
        }
        let answered = world.questions.answer(only(&self.facts(world)));
        if world.red && answered.is_some() && world.questions.none_open() {
            world.red = false;
            world.questions.clear();
        }
    }

    fn next(&self, world: &World) -> Vec<(String, World)> {
        let mut all = Vec::new();
        let mut with = |name: String, change: &dyn Fn(&mut World)| {
            let mut next = world.clone();
            change(&mut next);
            all.push((name, next));
        };
        for n in 0..self.askers.len() {
            if world.at[n] == At::NotYet {
                with(format!("{n} asks"), &|w| {
                    w.at[n] = At::Asks;
                    w.screen.push_back(n);
                    w.hooks.push(n);
                    if self.askers[n].main {
                        w.file.push(Line::Made(n));
                    }
                });
            }
        }
        for (i, n) in world.hooks.iter().enumerate() {
            with(format!("hook of {n}"), &|w| {
                w.hooks.remove(i);
                w.landed.push(*n);
                if !w.red {
                    w.questions.settle();
                }
                let facts = w.seen.then(|| self.facts(w));
                let asking = Asking {
                    call: self.hash(*n),
                    ..Asking::default()
                };
                w.questions.ask(asking, facts.as_ref().map(only));
                w.red = true;
                w.red_with_strip_off = true;
            });
        }
        // A hook takes less time than the user. One that lands after an answer
        // turns the dot red again, so what it hid until then is short.
        let front = world.screen.front().filter(|_| world.hooks.is_empty());
        if let Some(&n) = front {
            for key in self.keys {
                with(format!("{key:?} at {n}"), &|w| self.press(w, n, *key));
            }
        }
        if world.seen && world.read < world.file.len() {
            with("a line is read".into(), &|w| {
                w.read += 1;
                self.hear(w);
            });
        }
        if world.looks < self.looks {
            with("looks away or back".into(), &|w| {
                w.looks += 1;
                w.seen = !w.seen;
                if w.seen {
                    w.read = w.file.len();
                    self.hear(w);
                }
            });
        }
        all
    }

    fn press(&self, w: &mut World, n: usize, key: Key) {
        w.screen.pop_front();
        w.at[n] = At::Over;
        let main = self.askers[n].main;
        match key {
            Key::Allow | Key::Enter if main => w.file.push(Line::Went(n, CallState::Started)),
            Key::Say if main => w.file.push(Line::Went(n, CallState::Ended)),
            Key::Refuse if main => {
                w.file.push(Line::Went(n, CallState::Ended));
                w.file.push(Line::Interrupted);
                for other in 0..self.askers.len() {
                    if self.askers[other].main && w.at[other] == At::Asks {
                        w.at[other] = At::Over;
                    }
                }
                w.screen.retain(|other| !self.askers[*other].main);
            }
            _ => {}
        }
        if matches!(key, Key::Enter) {
            w.red = false;
            w.red_with_strip_off = false;
        }
    }

    fn go(&mut self, world: &World, told: &mut Vec<String>) {
        let waits = world.landed.iter().any(|n| world.at[*n] == At::Asks);
        assert!(
            !(waits && world.red_with_strip_off) || world.red,
            "HIDDEN: {told:#?}\n{world:#?}"
        );
        assert!(
            !world.red || world.red_with_strip_off,
            "red alone: {told:?}"
        );
        if !self.been.insert(format!("{world:?}")) {
            return;
        }
        let next = self.next(world);
        let over = world.at.iter().all(|at| *at == At::Over);
        if over && world.hooks.is_empty() && world.read == world.file.len() && world.red {
            self.red_for_nobody += 1;
        }
        for (name, world) in next {
            told.push(name);
            self.go(&world, told);
            told.pop();
        }
    }
}

fn play(name: &str, askers: &[Asker], keys: &[Key], looks: u32, seen: bool, from: usize) -> usize {
    let mut play = Play {
        askers,
        keys,
        from,
        looks,
        been: HashSet::new(),
        red_for_nobody: 0,
    };
    let world = World {
        at: vec![At::NotYet; askers.len()],
        screen: VecDeque::new(),
        hooks: Vec::new(),
        landed: Vec::new(),
        file: Vec::new(),
        read: 0,
        seen,
        looks: 0,
        questions: Questions::default(),
        red: false,
        red_with_strip_off: false,
    };
    play.go(&world, &mut Vec::new());
    let (states, red) = (play.been.len(), play.red_for_nobody);
    println!("ORDERS {name}: {states} states, {red} ends red for nobody");
    states
}

const NUMBERS: [Key; 3] = [Key::Allow, Key::Say, Key::Refuse];
const ALL: [Key; 4] = [Key::Allow, Key::Say, Key::Refuse, Key::Enter];

#[test]
fn two_calls_that_do_the_same_in_every_order() {
    let two = [main_agent("a"), main_agent("a")];
    assert!(play("two the same, numbers", &two, &NUMBERS, 0, true, 0) > 100);
    play("two the same, Enter too", &two, &ALL, 0, true, 0);
    play("two the same, looked away from", &two, &ALL, 2, true, 0);
    play("two the same, first seen late", &two, &ALL, 3, false, 0);
    for from in 1..4 {
        play("two the same, from the middle", &two, &ALL, 3, false, from);
    }
}

#[test]
fn two_calls_and_a_subagents_in_every_order() {
    let three = [main_agent("a"), main_agent("a"), subagent("a")];
    play(
        "a subagent's the same, numbers",
        &three,
        &NUMBERS,
        0,
        true,
        0,
    );
    play(
        "a subagent's the same, Enter",
        &three,
        &[Key::Allow, Key::Enter],
        0,
        true,
        0,
    );
    let three = [main_agent("a"), main_agent("b"), subagent("a")];
    play(
        "another between, Enter",
        &three,
        &[Key::Allow, Key::Enter],
        0,
        true,
        0,
    );
    play("another between, away", &three, &[Key::Allow], 2, true, 0);
}

#[test]
fn a_call_that_does_another_thing_between_in_every_order() {
    let two = [main_agent("a"), main_agent("b")];
    play("two things, looked away from", &two, &ALL, 2, true, 0);
    let three = [main_agent("a"), subagent("b"), subagent("a")];
    play("two subagents, refusals", &three, &NUMBERS, 0, true, 0);
}

#[test]
fn three_calls_that_do_the_same_in_every_order() {
    let three = [main_agent("a"); 3];
    play(
        "three the same, numbers",
        &three,
        &[Key::Allow, Key::Say],
        0,
        true,
        0,
    );
    play(
        "three the same, Enter",
        &three,
        &[Key::Allow, Key::Enter],
        0,
        true,
        0,
    );
}
