//! Keys of every sort in a random order, queued together and typed one by one:
//! each program reads the same bytes, and spyc ends in the same place.

use super::*;
use crate::pane::jar::test_dir::TestDir;
use crossterm::event::{KeyEventKind, MouseEvent, MouseEventKind};

/// How many random orders a run tries, and how many steps each has.
const SEEDS: u64 = 4;
const STEPS: usize = 60;

const TABS: [&str; 3] = ["a", "b", "c"];
/// What each program is sent at the end, so that all before it was read.
const LAST: &[u8] = b"<the last>";

/// The numbers a seed gives, the same in every run (xorshift).
struct Numbers(u64);

impl Numbers {
    const fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).unwrap() % end
    }

    fn some_of(&mut self, letters: &str, most: usize) -> String {
        let letters: Vec<char> = letters.chars().collect();
        let len = self.below(most) + 1;
        (0..len)
            .map(|_| letters[self.below(letters.len())])
            .collect()
    }
}

fn of_kind(c: char, mods: KeyModifiers, kind: KeyEventKind) -> Event {
    Event::Key(KeyEvent::new_with_kind(KeyCode::Char(c), mods, kind))
}

/// A key pressed, held for `repeats` and let go.
fn held(c: char, repeats: usize) -> Vec<Event> {
    let of = |kind| of_kind(c, KeyModifiers::NONE, kind);
    let mut events = vec![of(KeyEventKind::Press)];
    events.extend(std::iter::repeat_n(of(KeyEventKind::Repeat), repeats));
    events.push(of(KeyEventKind::Release));
    events
}

/// `^a` and `c`, each let go after the other was pressed.
fn chord_let_go(c: char) -> Vec<Event> {
    use KeyEventKind::{Press, Release};
    let (none, ctrl) = (KeyModifiers::NONE, KeyModifiers::CONTROL);
    vec![
        of_kind('a', ctrl, Press),
        of_kind(c, none, Press),
        of_kind('a', ctrl, Release),
        of_kind(c, none, Release),
    ]
}

/// Input typed with the pane focused, which is focused again after each step.
/// No arrow is among it: two within a wheel's gap are taken for one, by a clock.
fn at_random(numbers: &mut Numbers) -> Vec<Event> {
    const TEXT: &str = "abcnpjkxyz 0189;:/\n";
    const ALONE: [&str; 6] = ["^d", "^u", "^c", "\x1b", "^[", "\n"];
    // Each tab is typed at, whatever follows.
    let mut events = typed("x^anx^anx^an");
    for _ in 0..STEPS {
        let step = match numbers.below(16) {
            0..=4 => typed(&numbers.some_of(TEXT, 60)),
            5 => typed(ALONE[numbers.below(ALONE.len())]),
            6 => typed("^an"),
            7 => typed("^ap"),
            8 => typed(&format!("^ak{}^aj", numbers.some_of("jk", 5))),
            9 => typed(&format!("^\\{}^\\", numbers.some_of("jk", 5))),
            10 => typed(&format!("^z{}^z", numbers.some_of(TEXT, 5))),
            11 => vec![Event::Paste(numbers.some_of("pasted ", 40))],
            12 => held('h', numbers.below(5)),
            13 => chord_let_go(['n', 'p'][numbers.below(2)]),
            14 => typed("^axn"),
            _ => vec![
                Event::FocusLost,
                Event::FocusGained,
                Event::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    column: 5,
                    row: 28,
                    modifiers: KeyModifiers::NONE,
                }),
            ],
        };
        events.extend(step);
    }
    events
}

/// A tab for each of `names`, its program reading into `NAME/read`. `b`'s asks
/// for the kitty keyboard with releases.
fn with_tabs(names: &[&str], dir: &TestDir) -> Loop {
    let mut app = App::test_app_in_jars(dir.path().to_path_buf(), dir);
    for name in names {
        let at = dir.path().join(name);
        std::fs::create_dir(&at).unwrap();
        std::fs::write(at.join("let"), "").unwrap();
        let asks = if *name == "b" { "\\033[>3u" } else { "" };
        let body = asks_once_let_and_copies_to(&at.join("let"), asks, &at.join("read"));
        let program = script(&at, "reader.sh", &body).display().to_string();
        assert!(app.open_landed_tab_in(&program, &at));
        eventually("the program to read", || {
            app.drain_pane_output();
            let asked = tabs(&mut app).active().kitty_keyboard_flags() != 0;
            at.join("read").exists() && asked == (*name == "b")
        });
    }
    app.set_pane_focus(true);
    app.state.flash = None;
    Loop::new(app)
}

impl Loop {
    /// Queue `events` so many at a time, with what a pass lands first.
    fn type_by(&mut self, events: &[Event], many: usize) -> usize {
        let mut passes = 0;
        for some in events.chunks(many) {
            self.app.apply_pane_starts();
            self.app.drain_pane_output();
            passes += self.passes(some, |_| {}).len();
        }
        passes
    }

    /// All that the program of each of `names` read, which still runs.
    fn read_by(&mut self, names: &[&str], dir: &Path) -> Vec<String> {
        for tab in tabs(&mut self.app).tabs_mut() {
            assert!(!tab.info.suspended, "premise: each `^z` had its other");
            tab.pane.send_bytes(LAST).unwrap();
        }
        names
            .iter()
            .map(|name| {
                let mut got = Vec::new();
                eventually("the program to read all it was typed", || {
                    self.app.drain_pane_output();
                    got = std::fs::read(dir.join(name).join("read")).unwrap_or_default();
                    got.ends_with(LAST)
                });
                String::from_utf8_lossy(&got).into_owned()
            })
            .collect()
    }

    fn end_all(&mut self) {
        for tab in tabs(&mut self.app).tabs_mut() {
            tab.pane
                .shutdown_reporting(Duration::from_millis(500), || {});
        }
    }
}

/// What the programs read of `events`, `many` queued at a time, and where that
/// left spyc; with it how many passes it took.
fn outcome(events: &[Event], many: usize) -> ((Vec<String>, String), usize) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut on = with_tabs(&TABS, &dir);
        let passes = on.type_by(events, many);
        let normal = matches!(on.app.state.mode, Mode::Normal);
        let front = tabs(&mut on.app).active_info().cwd.clone();
        let front = front.file_name().map(std::ffi::OsStr::to_os_string);
        let project = on.app.state.active_project();
        let left = format!(
            "{front:?} normal={normal} {:?} {:?} {:?}",
            project.focus, project.pane.pane_prompt_buf, project.pane.last_pane_prompt
        );
        let read = on.read_by(&TABS, dir.path());
        on.end_all();
        ((read, left), passes)
    })
}

#[test]
fn each_program_reads_the_same_of_queued_keys_as_of_one_at_a_time() {
    for seed in 1..=SEEDS {
        let mut numbers = Numbers::new(seed);
        let events = at_random(&mut numbers);
        let (alone, by_one) = outcome(&events, 1);
        assert!(
            alone.0.iter().all(|read| read.len() > LAST.len()),
            "premise, seed {seed}: each tab was typed at: {alone:?}"
        );
        for many in [events.len(), 20 + numbers.below(90)] {
            let (together, passes) = outcome(&events, many);
            assert_eq!(together, alone, "seed {seed}, {many} at a time");
            assert!(
                passes < by_one / 2,
                "premise, seed {seed}, {many} at a time: {passes} of {by_one} passes"
            );
        }
    }
}

/// The tab closed by a chord among them: what is typed behind it is the next tab's,
/// and none of it the closed one's.
#[test]
fn keys_behind_a_tab_closed_among_them_are_the_next_tabs() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut on = with_tabs(&["a", "c"], &dir);
        let (before, after) = ("1".repeat(300), "2".repeat(300));
        on.queue(&format!("{before}^axy{after}"));
        let read = on.read_by(&["a"], dir.path());
        assert_eq!(read, [format!("{after}<the last>")]);
        let closed = std::fs::read_to_string(dir.path().join("c/read")).unwrap();
        assert!(before.starts_with(&closed), "{closed}");
        on.end_all();
    });
}

/// A program that ends in the middle: it reads what came first, and no other tab's
/// reads the rest.
#[test]
fn keys_behind_a_programs_end_reach_no_other() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut on = with_tabs(&["a"], &dir);
        let body = "stty raw -echo; : > ends.raw; exec head -c 100 > ends";
        let program = script(dir.path(), "ends.sh", body).display().to_string();
        assert!(on.app.open_landed_tab_in(&program, dir.path()));
        on.app.set_pane_focus(true);
        eventually("the program to set its terminal", || {
            on.app.drain_pane_output();
            dir.path().join("ends.raw").exists()
        });
        let text = "0123456789".repeat(60);
        on.type_by(&typed(&text), 150);
        eventually("the program to end", || {
            on.app.drain_pane_output();
            tabs(&mut on.app).active().is_closed()
        });
        on.type_by(&typed(&text), 150);
        let read = std::fs::read_to_string(dir.path().join("ends")).unwrap();
        assert_eq!(read, text[..100]);
        let other = tabs(&mut on.app).tabs_mut();
        other[0].pane.send_bytes(LAST).unwrap();
        let mut got = String::new();
        eventually("the other to read", || {
            got = std::fs::read_to_string(dir.path().join("a/read")).unwrap();
            !got.is_empty()
        });
        assert!(got.starts_with('<'), "{got}");
        on.end_all();
    });
}

/// The tab lands between two bursts, with keys queued before, as and after it does.
#[test]
fn keys_queued_as_a_tab_lands_are_read_in_order() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), gated_jar(dir.path()), HOLD);
        assert!(app.open_pane_tab_in(&reader(dir.path()), dir.path()));
        app.set_pane_focus(true);
        let mut on = Loop::new(app);
        let mut text = String::new();
        let mut more = |on: &mut Loop| {
            let some: String = (0..37)
                .map(|n| char::from(b'a' + ((text.len() + n) % 26) as u8))
                .collect();
            on.type_by(&typed(&some), some.len());
            text.push_str(&some);
        };
        more(&mut on);
        std::fs::write(dir.path().join("go"), "").unwrap();
        eventually("the tab to land", || {
            more(&mut on);
            !tabs(&mut on.app).active().starting()
        });
        more(&mut on);
        eventually("the program to set its terminal", || {
            dir.path().join("read.raw").exists()
        });
        std::fs::write(dir.path().join("let"), "").unwrap();
        more(&mut on);
        assert_eq!(read(&mut on, dir.path(), &text), text);
        end(&mut on.app);
    });
}
