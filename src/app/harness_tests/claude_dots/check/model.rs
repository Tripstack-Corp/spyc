//! Random orders of recorded lines, hooks and keys with every delay between
//! them, against a model of Claude Code that knows who waits. One step is a
//! tenth of a second. It asserts nothing: it prints wrong dots by direction.

use super::*;
use std::collections::{BTreeMap, VecDeque};

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn one_in(&mut self, n: u64) -> bool {
        n > 0 && self.next(n) == 0
    }
}

/// How the user and the agents behave. A zero is never.
#[derive(Clone, Copy)]
struct Way {
    name: &'static str,
    /// Background subagents ask one time in this many steps.
    subs: u64,
    /// A call allowed without a question starts beside an open question.
    beside: bool,
    forms: bool,
    refuses: u64,
    /// One number in this many is pressed twice, the second doing nothing.
    twice: u64,
    /// One answer in this many has digits typed in its text, then Enter.
    text: u64,
    enter: u64,
    /// One call in this many does what another has done.
    repeats: u64,
    /// The prompt box gets digits while nothing asks, one step in this many.
    composes: u64,
}

const PLAIN: Way = Way {
    name: "one agent, numbers only",
    subs: 0,
    beside: false,
    forms: false,
    refuses: 0,
    twice: 0,
    text: 0,
    enter: 0,
    repeats: 0,
    composes: 0,
};
const WAYS: [Way; 11] = [
    PLAIN,
    Way {
        name: "one agent, refusals too",
        refuses: 4,
        ..PLAIN
    },
    Way {
        name: "one agent, calls beside",
        beside: true,
        refuses: 4,
        ..PLAIN
    },
    Way {
        name: "one agent, beside, forms, texts, twice",
        beside: true,
        forms: true,
        refuses: 4,
        twice: 8,
        text: 8,
        ..PLAIN
    },
    Way {
        name: "subagents, numbers only",
        subs: 40,
        ..PLAIN
    },
    Way {
        name: "subagents, refusals too",
        subs: 40,
        refuses: 4,
        ..PLAIN
    },
    Way {
        name: "subagents, forms",
        subs: 40,
        forms: true,
        ..PLAIN
    },
    Way {
        name: "subagents, prompt box",
        subs: 40,
        composes: 30,
        ..PLAIN
    },
    Way {
        name: "all of it, with Enter",
        subs: 40,
        beside: true,
        forms: true,
        refuses: 4,
        twice: 8,
        text: 8,
        enter: 4,
        composes: 30,
        ..PLAIN
    },
    Way {
        name: "one agent, beside, calls repeated",
        beside: true,
        refuses: 4,
        repeats: 2,
        ..PLAIN
    },
    Way {
        name: "subagents, calls repeated",
        subs: 40,
        refuses: 4,
        repeats: 2,
        ..PLAIN
    },
];

struct Question {
    main: bool,
    id: u32,
    tool: &'static str,
    left: u32,
    /// The step its hook lands in.
    seen_at: u64,
}

struct Run<'a> {
    desk: &'a mut Desk,
    rng: Rng,
    now: u64,
    lag: u64,
    ids: u32,
    /// The calls that do what others do.
    repeated: std::collections::BTreeSet<u32>,
    prompt: u32,
    open: bool,
    /// A main call that runs, and the step it ends in.
    running: Option<(u32, &'static str, u64)>,
    questions: VecDeque<Question>,
    late: VecDeque<(u64, String)>,
    hooks: VecDeque<(u64, String)>,
    lines: BTreeMap<&'static str, String>,
}

impl Run<'_> {
    fn prompt_id(&self) -> String {
        format!("00000000-0000-4000-8000-0000009{:05}", self.prompt)
    }
    /// The next call's id.
    fn call(&mut self, way: Way) -> u32 {
        self.ids += 1;
        if self.rng.one_in(way.repeats) {
            self.repeated.insert(self.ids);
        }
        self.ids
    }
    /// What call `id` is to do: another thing than any other, unless it repeats.
    fn input(&self, id: u32) -> String {
        let n = if self.repeated.contains(&id) { 0 } else { id };
        format!(r#"{{"command":"make {n}"}}"#)
    }
    fn line(&mut self, mark: &'static str, tool: &str, id: u32) {
        const BASH: &str = r#"{"command":"touch pear.txt","description":"Make the pear file"}"#;
        let line = self.lines[mark]
            .replace(BASH, &self.input(id))
            .replace("\"Bash\"", &format!("\"{tool}\""))
            .replace("\"Write\"", &format!("\"{tool}\""))
            .replace("toolu_000017", &format!("toolu_{id:06}"))
            .replace("toolu_000033", &format!("toolu_{id:06}"))
            .replace("msg_0000", &format!("msg_{id}"))
            .replace(FIRST, &self.prompt_id())
            .replace(SECOND, &self.prompt_id());
        self.late.push_back((self.now + self.lag, line));
    }
    fn hook(&mut self, name: &str, tool: &str, id: u32) {
        let line = ask_line(&self.prompt_id(), tool);
        let line = line.replace(r#"{"command":"make"}"#, &self.input(id));
        let line = line
            .replace("PermissionRequest", name)
            .replace(
                "PreToolUse",
                if name == "PermissionRequest" {
                    "PreToolUse"
                } else {
                    name
                },
            )
            .replace(
                "\"tool_input\"",
                "\"background_tasks\":[],\"session_crons\":[],\"tool_input\"",
            );
        self.hooks.push_back((self.now + 1, line));
    }
    fn asks(&mut self, main: bool, tool: &'static str, way: Way) {
        let id = self.call(way);
        if main {
            self.line("\"tool_use\"", tool, id);
        }
        self.hook("PermissionRequest", tool, id);
        let left = if tool == "AskUserQuestion" {
            1 + self.rng.next(3) as u32
        } else {
            1
        };
        self.questions.push_back(Question {
            main,
            id,
            tool,
            left,
            seen_at: self.now + 1,
        });
    }
    fn starts(&mut self, tool: &'static str, way: Way) {
        let id = self.call(way);
        self.line("\"tool_use\"", tool, id);
        self.line(STARTED, tool, id);
        self.running = Some((id, tool, self.now + 2 + self.rng.next(20)));
    }
    fn agents(&mut self, way: Way) {
        if let Some((id, tool, _)) = self.running.filter(|r| r.2 <= self.now) {
            self.line(RESULT, tool, id);
            self.running = None;
        }
        if !self.open && self.rng.one_in(15) {
            self.prompt += 1;
            self.open = true;
            self.hook("UserPromptSubmit", "", 0);
            self.line(PROMPT, "", 0);
        }
        let asking = self.questions.iter().any(|q| q.main);
        if self.open && self.running.is_none() && (!asking || way.beside) && self.rng.one_in(6) {
            let tool = ["Bash", "Bash", "Write", "Read"][self.rng.next(4) as usize];
            match self.rng.next(10) {
                0..=2 if tool != "Read" => self.asks(true, tool, way),
                3 if way.forms && !asking => self.asks(true, "AskUserQuestion", way),
                4 if self.questions.is_empty() => {
                    self.open = false;
                    self.hook("Stop", "", 0);
                    self.line(TURN_ENDED, "", 0);
                }
                _ => self.starts(tool, way),
            }
        }
        // No Stop runs while a question is open: what it does to one today is
        // no part of this.
        if self.open && self.rng.one_in(way.subs) && !self.questions.iter().any(|q| !q.main) {
            let tool = ["Bash", "Write"][self.rng.next(2) as usize];
            self.asks(false, tool, way);
        }
    }
    fn user(&mut self, way: Way) {
        let Some(front) = self.questions.front() else {
            if self.rng.one_in(way.composes) {
                self.desk.press(digit('2'));
            }
            return;
        };
        if self.now < front.seen_at + 3 || !self.rng.one_in(12) {
            return;
        }
        let form = front.tool == "AskUserQuestion";
        let (enter, text) = (self.rng.one_in(way.enter), self.rng.one_in(way.text));
        if text && !form {
            // It waits on, with digits in its text, for a while.
            self.desk.press(digit('2'));
            if !self.rng.one_in(3) {
                return;
            }
        }
        let refuses = !form && !enter && self.rng.one_in(way.refuses);
        self.desk.press(match (enter || text, refuses) {
            (true, _) => KeyCode::Enter,
            (_, true) => digit('3'),
            _ => digit('1'),
        });
        if self.rng.one_in(way.twice) && !enter && !text {
            self.desk.press(digit('1'));
        }
        let front = self.questions.front_mut().unwrap();
        front.left -= 1;
        if front.left > 0 {
            return;
        }
        let done = self.questions.pop_front().unwrap();
        if !done.main {
            return;
        }
        if refuses {
            self.line(REFUSED, done.tool, done.id);
            self.line(INTERRUPTED, "", 0);
            self.questions.retain(|q| !q.main);
            self.running = None;
            self.open = false;
        } else if form {
            self.line(RESULT, done.tool, done.id);
        } else {
            self.line(STARTED, done.tool, done.id);
            self.running
                .get_or_insert((done.id, done.tool, self.now + 5));
        }
    }
    fn land(&mut self) -> AgentActivity {
        while self.hooks.front().is_some_and(|h| h.0 <= self.now) {
            let line = self.hooks.pop_front().unwrap().1;
            self.desk.hook_line(0, &line);
        }
        let mut lines = Vec::new();
        while self.late.front().is_some_and(|l| l.0 <= self.now) {
            lines.push(self.late.pop_front().unwrap().1);
        }
        if lines.is_empty() {
            self.desk.dot(0)
        } else {
            self.desk.write(0, &lines)
        }
    }
}

/// Steps wrong, spells of it and the longest spell.
#[derive(Default, Clone, Copy)]
struct Wrong(u64, u64, u64);

fn play(way: Way, strip: &str, lag: u64, seed: u64, tally: &mut BTreeMap<&'static str, Wrong>) {
    on("approval", |desk| {
        desk.app.cmd_agent_hud(strip);
        let find = |mark: &str| {
            let line = desk.tapes[0].lines.iter().find(|l| l.contains(mark));
            line.unwrap().clone()
        };
        let marks = [
            "\"tool_use\"",
            STARTED,
            RESULT,
            REFUSED,
            INTERRUPTED,
            TURN_ENDED,
            PROMPT,
        ];
        let lines = marks.map(|m| (m, find(m))).into();
        let mut run = Run {
            desk,
            rng: Rng(seed * 7919 + 1),
            now: 0,
            lag,
            ids: 100,
            repeated: std::collections::BTreeSet::new(),
            prompt: 0,
            open: false,
            running: None,
            questions: VecDeque::new(),
            late: VecDeque::new(),
            hooks: VecDeque::new(),
            lines,
        };
        let mut spell: (&str, u64) = ("", 0);
        for now in 0..600 {
            run.now = now;
            run.agents(way);
            run.user(way);
            let dot = run.land();
            let waits = run.questions.iter().any(|q| q.seen_at <= now);
            let wrong = match dot {
                Blocked if run.questions.is_empty() => "red, nobody waits",
                Working | Done | Idle | Waiting if waits => "HIDDEN",
                Done | Idle if run.open && run.questions.is_empty() => "at rest, it works",
                Working if !run.open && run.questions.is_empty() => "working, at rest",
                _ => "",
            };
            spell = if wrong == spell.0 {
                (wrong, spell.1 + 1)
            } else {
                (wrong, 1)
            };
            let entry = tally.entry(wrong).or_default();
            entry.0 += 1;
            entry.1 += u64::from(spell.1 == 1);
            entry.2 = entry.2.max(spell.1);
        }
    });
}

#[test]
fn m_random_orders() {
    let seeds = std::env::var("SEEDS").ok().and_then(|n| n.parse().ok());
    let seeds: u64 = seeds.unwrap_or(2);
    for way in WAYS {
        for (strip, lag) in [("off", 1), ("full", 1), ("full", 5), ("full", 30)] {
            let mut tally = BTreeMap::new();
            for seed in 1..=seeds {
                play(way, strip, lag, seed, &mut tally);
            }
            let said: Vec<String> = tally
                .iter()
                .filter(|(name, _)| !name.is_empty())
                .map(|(name, w)| {
                    format!(
                        "{name}: {:.1}% in {} spells, longest {:.1} s",
                        w.0 as f64 / (6 * seeds) as f64,
                        w.1,
                        w.2 as f64 / 10.0
                    )
                })
                .collect();
            println!(
                "TALLY {} | strip {strip} lag {:.1} | {}",
                way.name,
                lag as f64 / 10.0,
                said.join(" | ")
            );
        }
    }
}
