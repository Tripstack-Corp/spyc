//! A checker's random orders over what is typed into tabs as they start. Each
//! program writes what it reads under its own pid, which its tab names once it
//! has landed, so a key that went to another tab, twice, or out of its place shows
//! in the file it is in.
//!
//! `SPYC_HK_ORDERS` orders from `SPYC_HK_FROM`, `SPYC_HK_LONG` steps each;
//! `SPYC_HK_LAPSES` has jars end their lease too.

use super::*;
use crate::test_programs::held_until;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from((self.0 >> 11) % n as u64).unwrap()
    }
}

/// What each kind of program prints once let: marks, marks and kitty, cursor
/// keys, nothing. The last is an agent by its name.
const ASKS: [&str; 5] = [
    "\\033[?2004h",
    "\\033[?2004h\\033[>1u",
    "\\033[?1h",
    "",
    "\\033[?2004h\\033[>1u",
];
const MARKS: [bool; 5] = [true, true, false, false, true];
const KITTY: [bool; 5] = [false, true, false, false, true];

/// One thing typed: what its program is to read, and how much it counts as.
#[derive(Debug)]
struct Typed {
    reads: String,
    counts: usize,
}

#[derive(Debug, Default)]
struct Tab {
    kind: usize,
    resumes: bool,
    typed: Vec<Typed>,
    /// The program it landed with, which ran.
    pid: Option<u32>,
}

struct World {
    app: App,
    dir: PathBuf,
    rng: Rng,
    tabs: BTreeMap<String, Tab>,
    log: String,
    /// How much spyc said wasn't sent.
    said: usize,
    now: Instant,
    next: u32,
    programs: usize,
    lapses: bool,
}

/// The tab in view.
struct View {
    id: String,
    starting: bool,
    closed: bool,
    held: usize,
    resuming: bool,
    marks: bool,
    kitty: bool,
}

impl World {
    fn new(dir: &Path, seed: u64) -> Self {
        let held = held_until(&dir.join("let.$$"));
        let body = format!(
            ": > '{d}/began.'$$\n{held}\n[ -s '{d}/let.'$$ ] && exit 3\nexec '{jar}' \"$@\"\n",
            d = dir.display(),
            jar = built_jar().display(),
        );
        let mut app = jar_app(dir, script(dir, "checked-jar", &body), HOLD);
        app.runtime.jarless.chosen = seed.is_multiple_of(3);
        Self {
            app,
            dir: dir.to_path_buf(),
            rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            tabs: BTreeMap::new(),
            log: format!("seed {seed}\n"),
            said: 0,
            now: Instant::now(),
            next: 0,
            programs: 0,
            lapses: std::env::var_os("SPYC_HK_LAPSES").is_some(),
        }
    }

    fn note(&mut self, line: &str) {
        let _ = writeln!(self.log, "{line}");
    }

    fn view(&self) -> Option<View> {
        let tabs = self.app.runtime.project().pane_tabs.as_ref()?;
        let (pane, info) = (tabs.active(), tabs.active_info());
        Some(View {
            id: info.id.clone(),
            starting: pane.starting(),
            closed: pane.is_closed(),
            held: pane.held_bytes(),
            resuming: info.pending_resume_send.is_some(),
            marks: pane.known_paste_mode() == Some(true),
            kitty: pane.kitty_keyboard_flags() != 0,
        })
    }

    /// The ids of every tab, each project's in its place.
    fn ids(&self) -> Vec<(crate::app::state::ProjectId, Vec<String>)> {
        let sets = self.app.runtime.every_tab_set();
        sets.map(|(p, t)| (p, t.tabs().iter().map(|e| e.info.id.clone()).collect()))
            .collect()
    }

    fn hear(&mut self) {
        for event in self.app.state.events.take_pending() {
            self.note(&format!("    said: {} [{}]", event.text, event.ids));
            if let Some((_, rest)) = event.text.split_once("into this tab meanwhile (") {
                self.said += rest.split(' ').next().unwrap().parse::<usize>().unwrap();
            }
        }
    }

    /// A pass of the loop. A tab started again without a jar has another id,
    /// and is the same start to whoever typed.
    fn pass(&mut self) {
        self.now += Duration::from_millis(400);
        let before = self.ids();
        self.app.apply_pane_starts();
        for (project, was) in before {
            let Some((_, is)) = self.ids().into_iter().find(|(p, _)| *p == project) else {
                continue;
            };
            for (old, new) in was.into_iter().zip(is).filter(|(a, b)| a != b) {
                self.note(&format!("    {old} is {new} now"));
                let tab = self.tabs.remove(&old).unwrap();
                self.tabs.insert(new, tab);
            }
        }
        for (_, tabs) in self.app.runtime.every_tab_set() {
            for entry in tabs.tabs() {
                if entry.pane.starting() || entry.pane.is_closed() {
                    continue;
                }
                let (id, pid) = (&entry.info.id, entry.pane.process_id());
                let was = std::mem::replace(&mut self.tabs.get_mut(id).unwrap().pid, pid);
                assert!(was.is_none() || was == pid, "{id} ran twice\n{}", self.log);
            }
        }
        self.app.retake_lapsed_tabs();
        self.app.drain_pane_output();
        self.app.send_pending_resumes(self.now);
        self.hear();
    }

    fn open(&mut self) {
        let kind = self.rng.below(ASKS.len());
        let n = self.programs;
        self.programs += 1;
        let body = format!(
            "stty raw -echo; : > '{d}/raw.'$$; {held}; printf '{asks}'; \
             exec cat > '{d}/out.'$$\n",
            d = self.dir.display(),
            held = held_until(&self.dir.join(format!("go.{n}"))),
            asks = ASKS[kind],
        );
        let sub = self.dir.join(format!("p{n}"));
        std::fs::create_dir_all(&sub).unwrap();
        let name = if kind == 4 { "claude" } else { "reader" };
        let program = script(&sub, name, &body).display().to_string();
        let dir = self.dir.clone();
        assert!(self.app.open_pane_tab_in(&program, &dir));
        let resumes = kind == 4 && self.rng.below(2) == 0;
        if resumes {
            let info = tabs(&mut self.app).active_info_mut();
            info.pending_resume_send = Some(crate::pane::tabs::PendingResumeSend::Text {
                sid: "sid".into(),
                after: self.now,
            });
        }
        let id = self.view().unwrap().id;
        self.note(&format!(
            "open {id}: program {n}, kind {kind}, resumes {resumes}"
        ));
        let tab = Tab {
            kind,
            resumes,
            ..Tab::default()
        };
        self.tabs.insert(id, tab);
    }

    fn typed(&mut self, id: &str, reads: String, counts: usize) {
        let typed = Typed { reads, counts };
        self.tabs.get_mut(id).unwrap().typed.push(typed);
    }

    fn is_raw(&self, id: &str) -> bool {
        let pid = self.tabs[id].pid;
        pid.is_some_and(|pid| self.dir.join(format!("raw.{pid}")).exists())
    }

    /// Type something into the tab in view, when its program is one that may
    /// be typed at: starting, holding, or its terminal raw.
    fn type_some(&mut self) {
        let Some(v) = self.view() else { return };
        // With nothing held, what is typed amid a `/resume` was always part
        // of it.
        if !v.starting && (v.closed || v.held == 0 && (v.resuming || !self.is_raw(&v.id))) {
            return;
        }
        let kind = self.tabs[&v.id].kind;
        let id = v.id;
        for _ in 0..=self.rng.below(4) {
            self.next += 1;
            let c = char::from_u32(0x4e00 + self.next).unwrap();
            // A landed program that hasn't asked is sent what suits it then.
            match self.rng.below(6) {
                0 if MARKS[kind] && (v.starting || v.marks) => {
                    paste(&mut self.app, &format!("{c}\n{c}"));
                    self.typed(&id, format!("\x1b[200~{c}\n{c}\x1b[201~"), 7);
                }
                1 if KITTY[kind] && (v.starting || v.kitty) => {
                    press(&mut self.app, (KeyCode::Char(c), KeyModifiers::empty()));
                    press(&mut self.app, SHIFT_ENTER);
                    self.typed(&id, format!("{c}"), 1);
                    self.typed(&id, "\x1b[13;2u".into(), 1);
                }
                2 if !MARKS[kind] => {
                    paste(&mut self.app, &format!("{c}{c}"));
                    self.typed(&id, format!("{c}{c}"), 6);
                }
                3 if kind != 2 => {
                    press(&mut self.app, (KeyCode::Char(c), KeyModifiers::empty()));
                    press(&mut self.app, (KeyCode::Up, KeyModifiers::empty()));
                    self.typed(&id, format!("{c}"), 1);
                    self.typed(&id, "\x1b[A".into(), 1);
                }
                _ => {
                    press(&mut self.app, (KeyCode::Char(c), KeyModifiers::empty()));
                    self.typed(&id, format!("{c}"), 1);
                }
            }
        }
        let held = self.view().unwrap().held;
        self.note(&format!("type into {id}: up to {}, held {held}", self.next));
    }

    /// `^c`: what the tab holds is dropped, and it goes on.
    fn interrupt(&mut self) {
        let Some(v) = self.view() else { return };
        if !v.starting && (v.closed || v.resuming || !self.is_raw(&v.id)) {
            return;
        }
        press(&mut self.app, CTRL_C);
        let after = self.view().unwrap().held;
        self.note(&format!("^c in {}: held {}, then {after}", v.id, v.held));
        if v.held > 0 && after <= 1 {
            let typed = &mut self.tabs.get_mut(&v.id).unwrap().typed;
            let mut left = v.held;
            while left > 0 {
                left -= typed.pop().expect("what it held was typed").counts;
            }
        }
        self.typed(&v.id, "\x03".into(), 1);
    }

    /// One of the jars that wait goes on, or fails.
    fn let_one_go(&mut self, fails: bool) {
        let mut waiting: Vec<String> = std::fs::read_dir(&self.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter_map(|n| n.strip_prefix("began.").map(str::to_string))
            .filter(|n| !self.dir.join(format!("let.{n}")).exists())
            .collect();
        waiting.sort();
        if waiting.is_empty() {
            return;
        }
        let which = &waiting[self.rng.below(waiting.len())];
        // Whole at once: the jar looks at its size as soon as it is there.
        let made = self.dir.join("made");
        std::fs::write(&made, if fails { "no" } else { "" }).unwrap();
        std::fs::rename(&made, self.dir.join(format!("let.{which}"))).unwrap();
        self.note(&format!("jar {which} goes, fails {fails}"));
    }

    fn close(&mut self) {
        if let Some(v) = self.view() {
            self.note(&format!("close {}", v.id));
            self.app.drop_active_tab();
            self.hear();
        }
    }

    fn restart(&mut self) {
        let Some(v) = self.view() else { return };
        self.note(&format!("restart {}", v.id));
        self.app.restart_active_tab_now();
        let new = self.view().unwrap().id;
        self.note(&format!("    as {new}"));
        if new != v.id {
            let kind = self.tabs[&v.id].kind;
            let tab = Tab {
                kind,
                ..Tab::default()
            };
            self.tabs.insert(new, tab);
        }
        self.hear();
    }

    /// The project out of view, closed.
    fn close_project(&mut self) {
        let active = self.app.state.active;
        let other = self.app.state.projects.iter().map(|p| p.id);
        if let Some(id) = other.into_iter().find(|id| *id != active) {
            self.note("the other project closed");
            self.app.forget_project(id, "closed");
            self.app.state.projects.retain(|p| p.id != id);
            self.hear();
        }
    }

    fn step(&mut self) {
        match self.rng.below(24) {
            0..=2 if self.programs < 6 => self.open(),
            3..=9 => self.type_some(),
            10 => self.interrupt(),
            11 | 12 => {
                if let Some(tabs) = self.app.runtime.project_mut().pane_tabs.as_mut() {
                    tabs.switch_to(self.rng.below(tabs.tabs().len()));
                }
            }
            13 | 14 => self.let_one_go(false),
            15 if self.rng.below(2) == 0 => self.let_one_go(true),
            16 => self.restart(),
            17 if self.rng.below(2) == 0 => self.close(),
            18 => {
                let n = self.rng.below(self.programs);
                std::fs::write(self.dir.join(format!("go.{n}")), "").unwrap();
                self.note(&format!("program {n} goes on"));
            }
            19 => {
                let ids: Vec<_> = self.app.state.projects.iter().map(|p| p.id).collect();
                self.app.make_active(ids[self.rng.below(ids.len())]);
                self.note("to a project");
            }
            20 if self.lapses => {
                if let Some(v) = self.view().filter(|v| !v.starting && !v.closed) {
                    self.note(&format!("{} lapses, holding {}", v.id, v.held));
                    tabs(&mut self.app).active().host.sever_jar();
                }
            }
            21 if self.rng.below(6) == 0 => self.close_project(),
            _ => std::thread::sleep(Duration::from_millis(self.rng.below(60) as u64)),
        }
        self.pass();
    }

    /// What `id`'s program read, once it ran. A `^c` reads the same however the
    /// program had it, and so does a `/resume` whose Enter was sent again: that
    /// shows as unsent while the terminal, not raw yet, echoes it.
    fn read(&self, id: &str) -> Option<String> {
        let read = std::fs::read(self.dir.join(format!("out.{}", self.tabs[id].pid?))).ok()?;
        let read = String::from_utf8_lossy(&read).replace("\x1b[99;5u", "\x03");
        let Some(after) = read.strip_prefix("/resume sid") else {
            return Some(read);
        };
        let rest = after.trim_start_matches(['\r', '\n']);
        let enters = after.len() - rest.len();
        let most = 1 + usize::from(crate::app::RESTORE_RESUME_VERIFY_RETRIES);
        assert!(enters <= most, "{id} read {read:?}\n{}", self.log);
        let enter = if enters == 0 { "" } else { "\r" };
        Some(format!("/resume sid{enter}{rest}"))
    }

    /// What the jars and programs have made, by name.
    fn files(&self) -> Vec<String> {
        let all = std::fs::read_dir(&self.dir).unwrap();
        let mut names: Vec<_> = all
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn settle(&mut self) {
        for n in 0..self.programs {
            std::fs::write(self.dir.join(format!("go.{n}")), "").unwrap();
        }
        // Sooner than a jar gives up: what never comes shows as that.
        let until = Instant::now() + Duration::from_secs(40);
        loop {
            self.let_one_go(false);
            self.pass();
            let left = self.unread();
            if left.is_empty() {
                return;
            }
            assert!(
                Instant::now() < until,
                "{left}\n{:?}\n{}",
                self.files(),
                self.log
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn expected(tab: &Tab) -> String {
        let first = if tab.resumes { "/resume sid\r" } else { "" };
        let typed = tab.typed.iter().map(|t| t.reads.as_str());
        first.to_string() + &typed.collect::<String>()
    }

    /// Each tab in a live pane whose program has yet to read all it was typed.
    fn unread(&self) -> String {
        let mut left = String::new();
        for (_, tabs) in self.app.runtime.every_tab_set() {
            for entry in tabs.tabs() {
                let id = &entry.info.id;
                if entry.pane.is_closed() && !entry.pane.starting() && !entry.pane.lease_lapsed() {
                    continue;
                }
                let (read, want) = (self.read(id), Self::expected(&self.tabs[id]));
                if read.as_ref() != Some(&want) {
                    let _ = writeln!(left, "{id} read {read:?} and was typed {want:?}");
                }
            }
        }
        left
    }

    fn check(&self) {
        let (mut lost, mut unsure) = (0, 0);
        let live: Vec<&String> = (self.app.runtime.every_tab_set())
            .flat_map(|(_, t)| t.tabs())
            .filter(|e| !e.pane.is_closed())
            .map(|e| &e.info.id)
            .collect();
        for (id, tab) in &self.tabs {
            let (want, got) = (Self::expected(tab), self.read(id).unwrap_or_default());
            assert!(
                want.starts_with(&got),
                "{id} read {got:?} and was typed {want:?}\n{}",
                self.log
            );
            if live.contains(&id) {
                continue;
            }
            let counts: usize = tab.typed.iter().map(|t| t.counts).sum();
            // Its program may have been sent it, and ended before it read it.
            if tab.pid.is_some() {
                unsure += counts;
            } else {
                lost += counts;
            }
        }
        // A program whose tab went before it landed reads nothing.
        let pids: Vec<_> = self.tabs.values().filter_map(|tab| tab.pid).collect();
        for name in self.files() {
            let pid = name.strip_prefix("out.").map(|pid| pid.parse().unwrap());
            if pid.is_some_and(|pid| !pids.contains(&pid)) {
                let read = std::fs::read(self.dir.join(&name)).unwrap();
                assert!(read.is_empty(), "{name} read {read:?}\n{}", self.log);
            }
        }
        assert!(
            (lost..=lost + unsure).contains(&self.said),
            "{lost} bytes went nowhere, up to {unsure} more may have, and {} were said\n{}",
            self.said,
            self.log
        );
    }
}

fn number(name: &str, or: u64) -> u64 {
    std::env::var(name).map_or(or, |n| n.parse().unwrap())
}

fn one_order(seed: u64, long: u64) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut world = World::new(dir.path(), seed);
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        world.app.add_test_project(&elsewhere);
        world.open();
        for _ in 0..long {
            world.step();
        }
        world.settle();
        world.check();
        let sets = world.app.runtime.every_tab_set_mut();
        for (_, tabs) in sets {
            for tab in tabs.tabs_mut() {
                tab.pane
                    .shutdown_reporting(Duration::from_millis(500), || {});
            }
        }
        if std::env::var_os("SPYC_HK_SHOW").is_some() {
            println!("{}", world.log);
        }
    });
}

/// What is typed is read by the program of the tab it was typed into, whole, in
/// order and once, or said not to have gone.
#[test]
fn a_checkers_random_orders_keep_every_key() {
    let (from, long) = (number("SPYC_HK_FROM", 1), number("SPYC_HK_LONG", 40));
    let mut failed = Vec::new();
    for seed in from..from + number("SPYC_HK_ORDERS", 6) {
        if let Err(why) = std::panic::catch_unwind(|| one_order(seed, long)) {
            let why = why.downcast_ref::<String>().cloned().unwrap_or_default();
            println!("ORDER {seed} FAILED: {why}");
            failed.push(seed);
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}
