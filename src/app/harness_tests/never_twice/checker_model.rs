//! A checker's own short model of one tab, with the moves the runner in
//! `random_orders` can't make: `^a k` and what is typed next, a `^z` straight
//! after a lapse, a second spyc that takes the jar and goes again, and a project
//! closed and opened again with nothing settled in between.

use super::super::jar_signals;
use super::super::projects_open::{leader, with_three};
use super::*;
use crate::pane::jar::fake::Reading;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// `^a k`, `jj` in the file list, `^a j`, then a line at the pane.
    TypeAround,
    Line,
    CtrlZ,
    Restart,
    Lapse,
    Close,
    Reopen,
    /// Another spyc owns the jar, which has let this one go.
    Steal,
    /// That spyc goes, the jar and its program running on.
    ThiefGoes,
    Settle,
}
use Step::*;

/// Each step, as often as it is listed.
const STEPS: [Step; 16] = [
    TypeAround, Line, CtrlZ, CtrlZ, Restart, Restart, Lapse, Lapse, Lapse, Close, Close, Reopen,
    Reopen, Steal, ThiefGoes, Settle,
];

struct Model<'a> {
    app: &'a mut App,
    dir: PathBuf,
    /// The other project: the tab's gets a new id each time it opens.
    x: crate::app::state::ProjectId,
    /// The other spyc, and the socket of the jar it has.
    thief: Option<(OtherSpyc, PathBuf)>,
    /// The jar was another spyc's since this one last started or had it.
    stolen: bool,
    /// The program the thief took.
    theirs: Option<i32>,
    /// Whether a step since has asked this spyc to end it.
    to_end: bool,
    may: usize,
    words: usize,
    /// Lines typed for the focused program, by start, that it is owed.
    typed: Vec<String>,
    /// Whether a step has cut a connection, which takes the keys on their way:
    /// of a line, only some may come.
    lossy: bool,
    /// Set once the reader of the connection a step cut has found its end.
    cut: Option<Arc<AtomicBool>>,
    /// Whether this spyc is late to find that a jar has let it go.
    late: bool,
    /// What keeps it from finding that.
    end: Option<Reading>,
    /// What holds the start of a late spyc's `^a R` in a jar the thief has,
    /// until the thief goes.
    start: Option<std::sync::mpsc::Sender<()>>,
}

fn ctrl(app: &mut App, c: char) {
    let fx = app
        .handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
        .unwrap();
    jar_signals::run(app, fx);
}

fn press(app: &mut App, code: KeyCode) {
    let fx = app.handle_key(KeyEvent::from(code)).unwrap();
    jar_signals::run(app, fx);
}

impl Model<'_> {
    fn open(&self) -> bool {
        self.app.state.active != self.x
    }

    /// Until the tab's program, while it runs, has noted its start: one stopped
    /// before that would look gone.
    fn noted(&mut self) {
        let pid = tabs(self.app).active().host.process_id();
        let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) else {
            return;
        };
        eventually("the program to note its start", || {
            starts(&self.dir).contains(&pid) || !runs(pid)
        });
    }

    fn running(&self) -> Vec<i32> {
        (starts(&self.dir).into_iter())
            .filter(|p| runs(*p))
            .collect()
    }

    fn pass(&mut self) {
        let app = &mut *self.app;
        app.apply_pane_starts();
        app.drain_pane_output();
        app.retake_lapsed_tabs();
        app.snapshot_pane_routing();
        app.settle_jar_info();
        app.settle_stopped_programs();
        if self.open() {
            tabs(self.app).mark_exited();
        }
    }

    fn answer(&mut self) {
        if matches!(self.app.state.mode, Mode::Prompting(_)) {
            let read = (self.app.runtime.inputs_read).load(std::sync::atomic::Ordering::SeqCst);
            self.app.note_frame_drawn(read);
            (self.app.runtime.inputs_read).fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.app.runtime.inputs_handled = read + 1;
            press(self.app, KeyCode::Char('y'));
        }
    }

    fn focus_pane(&mut self) {
        self.app.clear_pager();
        self.app.set_pane_focus(true);
        self.app.snapshot_pane_routing();
    }

    fn line(&mut self) {
        self.words += 1;
        let word = format!("w{}", self.words);
        for c in word.chars() {
            press(self.app, KeyCode::Char(c));
        }
        press(self.app, KeyCode::Enter);
        self.typed.push(word);
    }

    /// Make `step`, when it can be. Whether it was.
    fn make(&mut self, step: Step) -> bool {
        let open = self.open();
        let (starting, closed) = if open {
            let pane = tabs(self.app).active();
            (pane.starting(), pane.is_closed())
        } else {
            (false, false)
        };
        let live = open && !starting && !closed;
        match step {
            Line if open => {
                self.focus_pane();
                self.line();
            }
            TypeAround if open => {
                self.focus_pane();
                ctrl(self.app, 'a');
                press(self.app, KeyCode::Char('k'));
                press(self.app, KeyCode::Char('j'));
                press(self.app, KeyCode::Char('j'));
                ctrl(self.app, 'a');
                press(self.app, KeyCode::Char('j'));
                self.line();
            }
            CtrlZ if open => {
                if live {
                    self.noted();
                }
                self.focus_pane();
                ctrl(self.app, 'z');
            }
            Restart if open => {
                if let (true, Some((_, socket))) = (self.late, &self.thief) {
                    let its = socket.display().to_string();
                    self.start = Some(super::checker::hold_next_start(&its));
                }
                self.app.restart_active_tab();
                self.answer();
                self.may += 1;
                self.to_end = true;
            }
            Lapse if live && self.thief.is_none() => {
                if self.end_found() {
                    return false;
                }
                self.lapse();
            }
            Close if open => {
                self.app.clear_pager();
                self.app.set_pane_focus(false);
                self.app.close_project();
                self.answer();
                self.to_end = true;
                assert!(!self.open(), "it didn't close: {:?}", self.app.flash_text());
            }
            Reopen if !open => {
                self.app.clear_pager();
                self.app.set_pane_focus(false);
                self.app.state.flash = None;
                leader(self.app, 'j');
                let listed =
                    |app: &App| app.state.pending_projects.as_ref().map_or(0, Vec::len) == 2;
                assert!(self.app.land_closed_rows(listed), "it is listed");
                press(self.app, KeyCode::Char('2'));
                let fx = self.app.land_open_folders();
                jar_signals::run(self.app, fx);
                if self.open() {
                    self.may += 1;
                } else {
                    let said = self.app.flash_text().unwrap_or_default().to_string();
                    assert!(said.contains("try again in a moment"), "refused: {said:?}");
                }
            }
            Steal if live && self.thief.is_none() => {
                if self.end_found() {
                    return false;
                }
                let socket = tabs(self.app).active().jar_socket().unwrap().to_path_buf();
                let token = token_of(self.app, &socket);
                let pid = tabs(self.app).active().host.process_id();
                self.theirs = pid.and_then(|p| i32::try_from(p).ok());
                self.to_end = false;
                self.lapse();
                eventually("the jar to have let it go", || owner_none(&socket));
                self.thief = Some((OtherSpyc::owning(&socket, &token), socket));
                self.stolen = true;
            }
            ThiefGoes => {
                let Some((thief, socket)) = self.thief.take() else {
                    return false;
                };
                let gone = thief.pid().to_string();
                drop(thief);
                if self.start.take().is_some() {
                    self.finds_the_end();
                    let theirs = self.theirs.expect("what the thief took");
                    eventually("the restart to end it", || !runs(theirs));
                }
                // Until then the jar refuses this spyc for one that has gone.
                // This one may have it back at once, or have ended its
                // program there: that jar goes, and says no more.
                let ended = self.theirs.filter(|_| self.to_end);
                eventually("the jar to have seen it go", || {
                    ended.is_some_and(|p| !runs(p))
                        || owner_none(&socket)
                        || jar_says(&socket, "owner_pid").is_some_and(|now| now != gone)
                });
            }
            Settle => {}
            _ => return false,
        }
        true
    }

    /// Whether the tab's connection has been found to have ended.
    fn end_found(&mut self) -> bool {
        let host = &tabs(self.app).active().host;
        host.closed_atomic.load(Ordering::Acquire)
    }

    /// The tab's jar lets this spyc go.
    fn lapse(&mut self) {
        self.lossy = true;
        let host = &tabs(self.app).active().host;
        self.cut = Some(Arc::clone(&host.closed_atomic));
        self.end = self.late.then(|| host.hold_jars_end());
        host.lapse_jar();
    }

    /// Let this spyc find that its jar has let it go.
    fn finds_the_end(&mut self) {
        if let Some(end) = self.end.take() {
            end.go_on();
        }
    }

    /// Whether the reader of a connection a step cut has yet to find its end:
    /// till then the tab still looks as it did, and nothing in it is wrong.
    fn cut_unseen(&mut self) -> bool {
        // A reader whose host has gone may end and find nothing.
        let unseen =
            |cut: &Arc<AtomicBool>| !cut.load(Ordering::Acquire) && Arc::strong_count(cut) > 1;
        if self.cut.as_ref().is_some_and(unseen) {
            return true;
        }
        self.cut = None;
        false
    }

    /// What this spyc has yet to see or do.
    fn unsettled(&mut self) -> Option<&'static str> {
        if self.cut_unseen() {
            self.finds_the_end();
            return Some("the end of its connection is to be found");
        }
        if !self.app.closes().going().is_empty() {
            return Some("a close is under way");
        }
        if self.app.runtime.pane_starts.awaited() > 0 {
            return Some("a start is under way");
        }
        if !self.open() {
            return None;
        }
        let entry = &mut tabs(self.app).tabs_mut()[0];
        let closed = entry.pane.is_closed();
        if entry.pane.starting() {
            Some("the tab starts")
        } else if entry.pane.lease_lapsed() {
            Some("its lease lapsed")
        } else if entry.pane.host.closed_atomic.load(Ordering::Acquire) && !closed {
            Some("its end is to be read")
        } else if entry.pane.detached() && !closed {
            Some("what it says of being detached is to be read")
        } else if closed {
            (!entry.info.shown_label().ends_with(']')).then_some("its end is unsaid")
        } else if entry.pane.host.awaits_its_jars_word()
            || entry.pane.kitty_answer_pending()
            || entry.pane.holds_input()
        {
            Some("its jar's word is awaited")
        } else {
            None
        }
    }

    fn settle(&mut self) {
        self.start = None;
        let mut patience = crate::patience::Patience::new("the tab to settle");
        loop {
            self.pass();
            assert!(self.running().len() <= 1, "two at once");
            let Some(waits) = self.unsettled() else { break };
            patience.tick(|| waits.to_string());
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    /// What must hold once all is settled.
    fn look(&mut self) -> Result<(), String> {
        let all = starts(&self.dir);
        if all.len() > self.may {
            return Err(format!("{all:?} started, {} asked for", self.may));
        }
        let typed = self.typed.join("\n") + "\n";
        for start in &all {
            let heard = std::fs::read_to_string(self.dir.join(format!("heard.{start}")));
            let heard = heard.unwrap_or_default();
            if self.lossy && in_order(&heard, &typed) {
                continue;
            }
            for line in heard.lines() {
                if !self.typed.iter().any(|t| t == line) {
                    return Err(format!("a program read {line:?}, never typed at it"));
                }
            }
        }
        // Nothing done to the tab here ends what another spyc has.
        if let (Some((thief, _)), Some(pid)) = (&self.thief, self.theirs)
            && !runs(pid)
        {
            return Err(format!(
                "{pid} was ended, and another spyc, {}, has it",
                thief.pid()
            ));
        }
        if !self.open() {
            let run = self.running();
            return if run.is_empty() || self.stolen {
                Ok(())
            } else {
                Err(format!("closed, and {run:?} runs, unnamed"))
            };
        }
        let label = tabs(self.app).active_info().shown_label();
        let detached = label.ends_with("[detached]");
        let its = tabs(self.app).active().jar_socket().map(Path::to_path_buf);
        // A restart may have given the tab a jar of its own since.
        if let Some((thief, socket)) = &self.thief
            && its.as_ref() == Some(socket)
            && !detached
        {
            let owner = ["owner", "owner_pid"].map(|k| jar_says(socket, k));
            return Err(format!(
                "{label:?}, and another spyc, {}, has its jar: {owner:?}",
                thief.pid()
            ));
        }
        if !label.ends_with(']') {
            // This spyc has it again.
            self.stolen = false;
            self.noted();
            let mut patience = crate::patience::Patience::new("the program to be as its tab says");
            loop {
                let run = self.running();
                let says = tabs(self.app).active_info().suspended;
                let is = |p: &i32| stopped(rustix::process::Pid::from_raw(*p).unwrap());
                if run.len() == 1 && is(&run[0]) == says {
                    return Ok(());
                }
                if run.is_empty() && !starts(&self.dir).is_empty() && all.len() == self.may {
                    return Err(format!("{label:?} says it runs, and nothing does"));
                }
                self.pass();
                patience.tick(|| format!("{label:?}, asleep {says}: {run:?}"));
                std::thread::sleep(Duration::from_millis(3));
            }
        }
        let run = self.running();
        if detached || run.is_empty() {
            return Ok(());
        }
        Err(format!("{label:?}, and {run:?} runs"))
    }
}

/// Whether `some` is `all` with characters left out: none twice, none early.
fn in_order(some: &str, all: &str) -> bool {
    let mut all = all.chars();
    some.chars().all(|c| all.any(|a| a == c))
}

#[test]
fn what_a_cut_connection_leaves_is_in_order_and_comes_once() {
    let typed = "w1\nw2\nw3\n";
    for left in ["", "w1\nw2\nw3\n", "w1w3\n", "ww3\n", "w2\n"] {
        assert!(in_order(left, typed), "{left:?}");
    }
    for never in ["w2w1\n", "w1\nw1\nw2\nw3\n", "w4\n", "w3\nw3\n"] {
        assert!(!in_order(never, typed), "{never:?}");
    }
}

/// The steps to make, in turn.
enum Order {
    /// Drawn: the dice, and how many steps are left.
    Drawn(u64, usize),
    /// Given, all settled after each.
    Given(std::vec::IntoIter<Step>),
    /// Given, nothing settled before the last.
    AtOnce(std::vec::IntoIter<Step>),
}

fn dice(at: &mut u64, n: usize) -> usize {
    *at ^= *at << 13;
    *at ^= *at >> 7;
    *at ^= *at << 17;
    usize::try_from(*at % u64::try_from(n).unwrap()).unwrap()
}

impl Order {
    const fn seeded(seed: u64, long: usize) -> Self {
        Self::Drawn(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1, long)
    }

    fn step(&mut self) -> Option<Step> {
        match self {
            Self::Drawn(at, left) => {
                *left = left.checked_sub(1)?;
                Some(STEPS[dice(at, STEPS.len())])
            }
            Self::Given(steps) | Self::AtOnce(steps) => steps.next(),
        }
    }

    /// Whether all is to settle after `step`, just made.
    fn settles(&mut self, step: Step) -> bool {
        match self {
            Self::Drawn(at, _) => step == Settle || dice(at, 2) == 0,
            Self::Given(_) => true,
            Self::AtOnce(_) => false,
        }
    }
}

/// Play `order`: the steps made, or what broke. `late`: this spyc finds that a
/// jar has let it go, and starts a tab again in a jar another has, only once
/// the model waits for that.
fn play(mut order: Order, late: bool) -> Result<Vec<Step>, String> {
    let mut result = Ok(Vec::new());
    with_three(|t| {
        let dir = short_dir();
        std::fs::write(t.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
        let tool = dir.path().join("tool");
        let body = crate::test_programs::notes_its_starts_and_lines();
        crate::fork_lock::write_program(&tool, format!("#!/bin/sh\n{body}\n")).unwrap();
        let (x, y_home) = (t.x, t.y_home.clone());
        let app = &mut t.app;
        app.runtime.jar_place.as_mut().unwrap().binary = built_jar();
        leader(app, '2');
        assert!(app.open_pane_tab_in(&tool.display().to_string(), &y_home));
        let mut model = Model {
            app,
            dir: dir.path().to_path_buf(),
            x,
            thief: None,
            stolen: false,
            theirs: None,
            to_end: false,
            may: 1,
            words: 0,
            typed: Vec::new(),
            lossy: false,
            cut: None,
            late,
            end: None,
            start: None,
        };
        let mut made = Vec::new();
        let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            model.settle();
            while let Some(step) = order.step() {
                if !model.make(step) {
                    continue;
                }
                made.push(step);
                if model.running().len() > 1 {
                    return Err("two at once".to_string());
                }
                if order.settles(step) {
                    model.settle();
                    model.look()?;
                } else {
                    model.pass();
                }
            }
            model.settle();
            model.look()
        }));
        let said = match played {
            Ok(said) => said,
            Err(panic) => Err((panic.downcast_ref::<String>().cloned())
                .or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string))
                .unwrap_or_default()),
        };
        model.finds_the_end();
        drop(model.thief.take());
        if model.open() {
            end(model.app);
        }
        for pid in starts(dir.path()).into_iter().filter(|p| runs(*p)) {
            super::survivors::end_it(pid);
        }
        let flash = model.app.flash_text();
        result = match said {
            Ok(()) => Ok(made),
            Err(why) => Err(format!("{why}\n  {made:?}\n  said {flash:?}")),
        };
    });
    result
}

/// `SPYC_CHECKER_ORDERS` of them (40), from `SPYC_CHECKER_FROM` (1).
#[test]
fn a_checkers_random_orders_hold() {
    let asked = |name: &str, or: u64| {
        std::env::var(name).map_or(or, |said| said.parse().expect("a number"))
    };
    let (from, n) = (
        asked("SPYC_CHECKER_FROM", 1),
        asked("SPYC_CHECKER_ORDERS", 40),
    );
    let (mut broke, mut steps) = (Vec::new(), 0);
    for seed in from..from + n {
        match play(Order::seeded(seed, 14), false) {
            Ok(made) => {
                println!("seed {seed}: {made:?}");
                steps += made.len();
            }
            Err(why) => {
                let why = format!("seed {seed}: {why}");
                println!("{why}");
                broke.push(why);
                // Each may take the hang guard's two minutes.
                if broke.len() == 3 {
                    println!("stopped at seed {seed}");
                    break;
                }
            }
        }
    }
    println!("{n} orders, {steps} steps made, {} broke", broke.len());
    assert!(steps > 0, "nothing was played");
    assert!(broke.is_empty(), "{}", broke.join("\n"));
}

/// Seeds that broke once on a busy machine, the end of each connection a step
/// cuts now found as late as it can be: a tab isn't taken for this spyc's again
/// before it has heard that its jar let it go.
#[test]
fn seeds_that_broke_hold_when_the_end_is_found_late() {
    let mut broke = Vec::new();
    for seed in [12, 91_999] {
        match play(Order::seeded(seed, 14), true) {
            Ok(made) => println!("seed {seed}, late: {made:?}"),
            Err(why) => broke.push(format!("seed {seed}, late: {why}")),
        }
    }
    assert!(broke.is_empty(), "{}", broke.join("\n"));
}

/// Another spyc has the jar before this one finds that it was let go: the tab
/// isn't this one's again because it still looks so, and what runs on once its
/// project is closed is the other's.
#[test]
fn a_tab_whose_end_is_yet_to_be_found_is_not_taken_for_ours() {
    let mut broke = Vec::new();
    for order in [
        vec![Steal, Close],
        vec![Steal, ThiefGoes, Close],
        vec![Steal, Close, Reopen],
        vec![Lapse, Close],
        vec![Lapse, CtrlZ],
        vec![Lapse, Restart],
    ] {
        match play(Order::Given(order.clone().into_iter()), true) {
            Ok(made) => assert_eq!(made, order, "premise: each step is made"),
            Err(why) => broke.push(why),
        }
    }
    assert!(broke.is_empty(), "{}", broke.join("\n"));
}

/// Another spyc has the jar and this one hasn't heard: a close leaves that
/// one's program alone, and a restart that gets to the jar as that one goes
/// ends the program there, so the jar goes too and says nothing more.
#[test]
fn what_is_done_to_a_taken_tab_at_once_is_as_the_jar_then_is() {
    let mut broke = Vec::new();
    for order in [
        vec![Steal, Close],
        vec![Steal, Restart, ThiefGoes],
        vec![Steal, Restart, ThiefGoes, Close],
    ] {
        match play(Order::AtOnce(order.clone().into_iter()), true) {
            Ok(made) => assert_eq!(made, order, "premise: each step is made"),
            Err(why) => broke.push(why),
        }
    }
    assert!(broke.is_empty(), "{}", broke.join("\n"));
}
