//! A project closed, opened again and closed as its tab starts, in random orders:
//! its starts held, failing or told to end, landing in any order, then spyc stays,
//! quits or is killed, and the next one restores. The tab's program never runs
//! twice, none runs that nothing names, and the tab can be started again.

use super::super::projects_open::{leader, with_three};
use super::super::{jar_signals, left_by_a_gone_spyc};
use super::checker::hold_next_start;
use super::checker_model::{answer, dice};
use super::*;
use crate::pane::launch::stops;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Close,
    Reopen,
    /// The tab's next start is held before it does anything.
    Late,
    /// The start held first goes on.
    FirstGoes,
    /// The one held last does.
    LastGoes,
    /// What has landed is taken.
    Land,
    /// Until a start lands, for a moment at most.
    Rest,
    /// The next reopening finds no `spyc-jar`.
    Fails,
    /// The next start fails once its program runs, which is told to end.
    Stops,
}
use Step::*;

/// Each step, as often as it is listed.
const STEPS: [Step; 18] = [
    Close, Close, Close, Close, Reopen, Reopen, Reopen, Reopen, Late, Late, Late, FirstGoes,
    LastGoes, Land, Rest, Rest, Fails, Stops,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    Stays,
    Quits,
    Killed,
}

struct Scene<'a> {
    app: &'a mut App,
    x_home: PathBuf,
    y_home: PathBuf,
    dir: PathBuf,
    command: String,
    tab: String,
    /// Each lets a held start go on as it drops.
    held: Vec<std::sync::mpsc::Sender<()>>,
    /// The next reopening finds no `spyc-jar`.
    no_jar: bool,
    /// Whether a start was made to fail.
    failed: bool,
    /// How many starts were asked for.
    may: usize,
    /// Whether spyc was killed: a program it had just started may be named by
    /// its start's mark alone, which its project's opening reads.
    killed: bool,
}

impl Scene<'_> {
    fn open(&self) -> bool {
        self.app.state.active_project().anchor() == self.y_home
    }

    fn running(&self) -> Vec<i32> {
        let all = starts(&self.dir).into_iter();
        all.filter(|p| runs(*p)).collect()
    }

    fn pass(&mut self) {
        self.app.apply_pane_starts();
        self.app.drain_pane_output();
        if self.open() {
            tabs(self.app).mark_exited();
        }
    }

    fn close(&mut self) {
        self.app.clear_pager();
        self.app.set_pane_focus(false);
        self.app.close_project();
        answer(self.app);
        assert!(!self.open(), "it didn't close: {:?}", self.app.flash_text());
    }

    /// Open the closed project from `Space j`, unless its tab is still being
    /// ended. What spyc said.
    fn reopen(&mut self) -> String {
        self.app.clear_pager();
        self.app.set_pane_focus(false);
        self.app.state.flash = None;
        leader(self.app, 'j');
        let listed = |app: &App| app.state.pending_projects.as_ref().map_or(0, Vec::len) == 2;
        assert!(self.app.land_closed_rows(listed), "it is listed");
        let place = self.app.runtime.jar_place.as_mut().unwrap();
        let binary = place.binary.clone();
        if self.no_jar {
            place.binary = self.dir.join("no-jar");
        }
        self.app.handle_key(key('2')).unwrap();
        let fx = self.app.land_open_folders();
        jar_signals::run(self.app, fx);
        self.app.runtime.jar_place.as_mut().unwrap().binary = binary;
        let said = self.app.flash_text().unwrap_or_default().to_string();
        if self.open() {
            self.failed |= std::mem::take(&mut self.no_jar);
            self.may += 1;
        } else {
            assert!(said.contains("try again in a moment"), "refused: {said:?}");
        }
        said
    }

    /// Make `step`, when it can be. Whether it was.
    fn make(&mut self, step: Step) -> bool {
        match step {
            Close if self.open() => self.close(),
            Reopen if !self.open() => _ = self.reopen(),
            Late => self.held.push(hold_next_start(&self.tab)),
            FirstGoes if !self.held.is_empty() => drop(self.held.remove(0)),
            LastGoes if self.held.len() > 1 => drop(self.held.pop()),
            Land => self.pass(),
            Rest => _ = self.app.runtime.pane_starts.wait(Duration::from_millis(40)),
            Fails if !self.no_jar => self.no_jar = true,
            Stops if !self.failed => {
                stops::ask(&self.command);
                self.failed = true;
            }
            _ => return false,
        }
        true
    }

    /// Until every start has landed and every close is over.
    fn settle(&mut self) -> Result<(), String> {
        self.held.clear();
        let mut patience = crate::patience::Patience::new("the tab to settle");
        loop {
            self.pass();
            self.one_at_most()?;
            let starting = self.open() && tabs(self.app).active().starting();
            let awaited = self.app.runtime.pane_starts.awaited();
            let going = self.app.closes().going();
            if !starting && awaited == 0 && going.is_empty() {
                return Ok(());
            }
            patience.tick(|| format!("starting {starting}, {awaited} awaited, {going:?}"));
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    fn one_at_most(&self) -> Result<(), String> {
        let run = self.running();
        if run.len() < 2 {
            return Ok(());
        }
        Err(format!("{run:?} run at once"))
    }

    /// spyc goes as a kill leaves it: what its starts began runs on in its jars,
    /// with no owner, and no more is saved. Their threads come to an end first,
    /// which a killed spyc's wouldn't.
    fn killed(&mut self) {
        self.held.clear();
        eventually("the starts and closes under way to be over", || {
            for start in self.app.runtime.pane_starts.drain() {
                start.sever();
            }
            self.app.runtime.pane_starts.awaited() == 0 && self.app.closes().going().is_empty()
        });
        for (_, host) in self.app.jar_hosts() {
            host.sever_jar();
        }
        self.its_marks_are_a_gone_spycs();
    }

    /// The marks this process made for its starts, as made by a spyc that has
    /// gone: the next one here has the same pid.
    fn its_marks_are_a_gone_spycs(&self) {
        let tokens = &self.app.runtime.jar_place.as_ref().unwrap().tokens;
        for entry in std::fs::read_dir(tokens).unwrap().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "starting") {
                continue;
            }
            let said = std::fs::read(&path).unwrap();
            let mut mark: serde_json::Value = serde_json::from_slice(&said).unwrap();
            mark["pid"] = i32::MAX.into();
            mark["started"] = 1.into();
            std::fs::write(&path, mark.to_string()).unwrap();
        }
    }

    /// The next spyc, which restores what this one saved.
    fn next_spyc(&mut self, then: Then) -> Result<(), String> {
        if then == Then::Quits {
            self.app.save_session();
            self.held.clear();
            self.app.run_teardown();
            let run = self.running();
            if !run.is_empty() {
                return Err(format!("{run:?} run on after a quit"));
            }
        } else {
            self.app.autosave_now();
            self.killed = true;
            self.killed();
        }
        let mut next = App::test_app(self.x_home.clone());
        next.ready_test_project(next.state.active, &self.x_home);
        next.state.session_id = Some(crate::state::sessions::new_id());
        next.runtime.jar_place = self.app.runtime.jar_place.clone();
        let gone = std::mem::replace(self.app, next).state.session_id;
        let saved = gone.and_then(crate::state::sessions::saved);
        let mut saved = saved.ok_or("nothing was saved")?;
        left_by_a_gone_spyc(&mut saved);
        crate::state::sessions::save_session(&saved).unwrap();
        self.may += 1;
        let fx = self.app.restore_session(&saved);
        jar_signals::run(self.app, fx);
        let y = (self.app.state.open_projects()).find(|p| p.anchor() == self.y_home);
        if let Some(y) = y.map(|p| p.id) {
            self.app.switch_project(y);
        }
        self.settle()
    }

    /// A program told to end outlives a spyc killed meanwhile: the tab that shows
    /// `label` names it, or its jar, and starts again once it has gone.
    fn end_what_it_names(&mut self, label: &str) -> Result<(), String> {
        let mut looks = 0;
        while !self.running().is_empty() && looks < 100 {
            std::thread::sleep(Duration::from_millis(20));
            looks += 1;
        }
        for pid in self.running() {
            let text = held_text(self.app).replace('\n', "");
            let named = tabs(self.app).active().detached() || text.contains(&pid.to_string());
            if !named {
                return Err(format!("{label}: {pid} runs, unnamed: {text}"));
            }
            println!("ended by its name: {label}: {text}");
            super::survivors::end_it(pid);
        }
        Ok(())
    }

    /// What must hold in the end: the tab, its project open again, runs its one
    /// program, or does after `^a R` where a start was made to fail.
    fn look(&mut self) -> Result<(), String> {
        self.settle()?;
        if !self.open() {
            let run = self.running();
            if !run.is_empty() && !self.killed {
                return Err(format!("closed, and {run:?} run, unnamed"));
            }
            let said = self.reopen();
            if !self.open() {
                return Err(format!("never opened again: {said}"));
            }
            self.settle()?;
        }
        let mut label = tabs(self.app).active_info().shown_with_end();
        if label.ends_with(')') && self.failed {
            stops::made(&self.command);
            self.end_what_it_names(&label)?;
            self.app.clear_pager();
            self.app.set_pane_focus(true);
            self.app.restart_active_tab();
            answer(self.app);
            self.may += 1;
            self.settle()?;
            label = tabs(self.app).active_info().shown_with_end();
        }
        if label.ends_with(')') {
            let run = self.running();
            let said = held_text(self.app).replace('\n', "");
            // Its last start ran nothing, and no save says so: nothing starts,
            // since nothing could tell that from a program still running.
            if self.killed && run.is_empty() && said.contains("can't be restarted") {
                println!("refused after a kill: {label}");
                return Ok(());
            }
            return Err(format!("{label}: {run:?} run: {said}"));
        }
        eventually("its program to note its start", || {
            self.running().len() == 1
        });
        let all = starts(&self.dir);
        if all.len() > self.may {
            return Err(format!("{all:?} started, {} asked for", self.may));
        }
        Ok(())
    }
}

/// Play the order that `seed` draws, and what spyc does `then`: the steps made,
/// and what broke.
fn play(seed: u64, then: Then) -> (Vec<Step>, Result<(), String>) {
    let mut at = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let order: Vec<Step> = (0..16).map(|_| STEPS[dice(&mut at, STEPS.len())]).collect();
    played(&order, then)
}

fn played(order: &[Step], then: Then) -> (Vec<Step>, Result<(), String>) {
    let mut made = Vec::new();
    let result = in_a_scene(
        |_| built_jar(),
        |scene| {
            order.iter().try_for_each(|step| {
                if scene.make(*step) {
                    made.push(*step);
                }
                scene.one_at_most()
            })?;
            if then != Then::Stays {
                scene.next_spyc(then)?;
            }
            scene.look()
        },
    );
    (made, result)
}

/// Do `play` with a project open, a command running in its one tab, in a jar
/// of the binary that `jar` gives for the test's directory.
fn in_a_scene(
    jar: impl FnOnce(&Path) -> PathBuf,
    play: impl FnOnce(&mut Scene) -> Result<(), String>,
) -> Result<(), String> {
    let mut result = Ok(());
    with_three(|t| {
        let dir = short_dir();
        let command = marking(dir.path());
        let app = &mut t.app;
        app.state.session_name = Some("OTTER".into());
        app.state.session_id = Some(crate::state::sessions::new_id());
        let place = app.runtime.jar_place.as_mut().unwrap();
        place.binary = jar(dir.path());
        // Beside the sessions, where a restore reads the marks.
        let sessions = crate::state::sessions::sessions_dir().unwrap();
        place.tokens = sessions.with_file_name("jar-tokens");
        leader(app, '2');
        assert!(app.open_pane_tab_in(&command, &t.y_home));
        land(app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        app.autosave_now();
        let mut scene = Scene {
            tab: tabs(app).active_info().id.clone(),
            app,
            x_home: t.x_home.clone(),
            y_home: t.y_home.clone(),
            dir: dir.path().to_path_buf(),
            command,
            held: Vec::new(),
            no_jar: false,
            failed: false,
            may: 1,
            killed: false,
        };
        result = play(&mut scene);
        stops::made(&scene.command);
        scene.held.clear();
        if scene.open() {
            end(scene.app);
        }
        for pid in scene.running() {
            super::survivors::end_it(pid);
        }
    });
    result
}

/// `SPYC_CLOSED_ORDERS` of them (24), from `SPYC_CLOSED_FROM` (1), each with one
/// of what spyc does then.
#[test]
fn a_tab_closed_and_opened_as_it_starts_is_never_lost_or_run_twice() {
    let asked = |name: &str, or: u64| {
        std::env::var(name).map_or(or, |said| said.parse().expect("a number"))
    };
    let (from, n) = (
        asked("SPYC_CLOSED_FROM", 1),
        asked("SPYC_CLOSED_ORDERS", 24),
    );
    let (mut broke, mut closed_twice) = (Vec::new(), 0);
    for seed in from..from + n {
        let then = [Then::Stays, Then::Quits, Then::Killed][usize::try_from(seed % 3).unwrap()];
        let (made, result) = play(seed, then);
        println!("seed {seed}: {made:?}, {then:?}: {result:?}");
        closed_twice += usize::from(made.iter().filter(|s| **s == Close).count() > 1);
        if let Err(why) = result {
            broke.push(format!("seed {seed}: {made:?}, {then:?}: {why}"));
        }
    }
    println!(
        "{n} orders, {closed_twice} closed twice or more, {} broke",
        broke.len()
    );
    assert!(closed_twice > 0, "premise: a project is closed again");
    assert!(broke.is_empty(), "{}", broke.join("\n"));
}

/// A quit as a tab opened again waits for its last jar to go: its start gives
/// up, having begun nothing, and the program before it was told to end as the
/// project closed, so the next spyc starts the tab.
#[test]
fn a_quit_as_a_tab_opened_again_waits_for_its_jar_has_it_started_again() {
    let result = in_a_scene(
        |dir| pausing_jar(dir, "files-gone", ""),
        |scene| {
            // Started since the last save, so only its start's mark names it.
            scene.close();
            scene.reopen();
            scene.settle()?;
            eventually("its program to note its start", || {
                scene.running().len() == 1
            });
            let gone = scene.dir.join("files-gone");
            fifo(&gone);
            scene.close();
            let going = reached(&gone);
            assert!(scene.running().is_empty(), "premise: the close ended it");
            scene.reopen();
            assert!(scene.open(), "premise: it is open again");
            eventually("the tab to wait for its jar", || {
                scene.pass();
                held_text(scene.app).contains("once its jar has gone")
            });
            // The quit waits for that jar too: it goes once the tab has.
            let start = tabs(scene.app).active().watched_by().cloned().unwrap();
            let goes = std::thread::spawn(move || {
                while start.wanted() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                drop(going);
            });
            scene.next_spyc(Then::Quits)?;
            goes.join().unwrap();
            scene.look()
        },
    );
    assert_eq!(result, Ok(()));
}

/// A project closed as its tab's start is about to begin, past its last look at
/// whether the tab is wanted: it begins nothing, or it would beside the start of
/// the same tab opened again, which takes it to have begun nothing.
#[test]
fn a_closed_projects_start_past_its_last_look_begins_nothing() {
    use crate::pane::earlier::{Earlier, How, PtyStart, start_program};
    let result = in_a_scene(
        |_| built_jar(),
        |scene| {
            scene.close();
            scene.settle()?;
            let held = hold_next_start(&scene.tab);
            scene.reopen();
            assert!(scene.open(), "premise: its last jar has gone");
            let start = tabs(scene.app).active().host.forget.clone();
            scene.close();
            let slave = std::fs::File::open("/dev/null").unwrap().into();
            let how = How::Pty(PtyStart {
                slave: &slave,
                argv: &["/nonexistent/program".to_string()],
                cwd: Path::new("/"),
                env: &[],
            });
            let spawned = start_program(Earlier::Ended, &start, how);
            assert!(spawned.is_err(), "premise: there is no such program");
            let began = start.still_goes_by().is_none();
            drop(held);
            scene.look()?;
            assert!(!began, "it went on to its spawn");
            Ok(())
        },
    );
    assert_eq!(result, Ok(()));
}
