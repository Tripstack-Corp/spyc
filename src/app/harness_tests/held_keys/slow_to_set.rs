//! A checker's questions of a program that is slow to set its terminal, or
//! never does: what waits for it, for how long, what that costs, and whether
//! all of it comes.

use super::super::held_lines::flash;
use super::*;
use crate::test_programs::held_until;
use std::fmt::Write as _;
use std::time::Duration;

/// A program called `name` that reads by the line, an interrupt noted in
/// `dir/ID.int`, till `dir/ID.go` is there. Then its terminal is raw, it prints
/// `says`, a `printf` format, and copies what it reads into `dir/ID`.
fn slow(dir: &Path, name: &str, id: &str, says: &str) -> String {
    let at = dir.join(id);
    let own = dir.join(format!("of-{id}"));
    std::fs::create_dir_all(&own).unwrap();
    let body = format!(
        "trap \": > '{at}.int'\" INT; : > '{at}.up'; {}; stty raw -echo; : > '{at}.raw'; \
         printf '{says}'; exec cat > '{at}'\n",
        held_until(&dir.join(format!("{id}.go"))),
        at = at.display(),
    );
    script(&own, name, &body).display().to_string()
}

fn is_up(dir: &Path, id: &str) {
    let up = dir.join(format!("{id}.up"));
    eventually("the program to run", || up.exists());
}

/// Wait until a plain key typed into a tab that lands from here on has gone:
/// the plain wait of every tab before it is over.
fn plain_waits_end(app: &mut App, dir: &Path) {
    assert!(app.open_pane_tab_in("cat", dir));
    types(app, "x");
    eventually("a plain key's wait to end", || {
        pass(app);
        let later = tabs(app).active();
        !later.starting() && !later.holds_input()
    });
    assert!(!tabs(app).active().is_closed(), "premise: it never ran");
    // The pass that let it go may have looked at another tab before that one's
    // wait was over: this one looks at each after.
    pass(app);
}

/// `text` as keys: an Enter, `^c`, `^d`, `^u` and Backspace by their bytes.
fn keys(app: &mut App, text: &str) {
    for c in text.chars() {
        let (code, mods) = match c {
            '\r' => (KeyCode::Enter, KeyModifiers::empty()),
            '\x7f' => (KeyCode::Backspace, KeyModifiers::empty()),
            '\x03' => CTRL_C,
            '\x04' => (KeyCode::Char('d'), KeyModifiers::CONTROL),
            '\x15' => (KeyCode::Char('u'), KeyModifiers::CONTROL),
            c => (KeyCode::Char(c), KeyModifiers::empty()),
        };
        press(app, (code, mods));
    }
}

/// Only a line that its terminal would cut has the long wait: what stands before
/// it goes after the short one, an interrupt above all, as do lines short each
/// and a line that is taken back.
#[test]
fn only_a_line_that_would_be_cut_waits_for_the_terminal() {
    let long = "0123456789".repeat(500);
    let lines = "0123456789\r".repeat(500);
    // A terminal takes 1,024 bytes of a line on macOS and 4,096 on Linux.
    let most = if cfg!(target_os = "macos") {
        1024
    } else {
        4096
    };
    let (under, over) = ("u".repeat(most - 100), "o".repeat(most + 1));
    // What is typed, how much of it still waits after the short wait, and what
    // the program reads, `plain`.
    let cases = [
        ("short", "short".to_string(), 0, "short".to_string()),
        ("a long line", long.clone(), 5000, long.clone()),
        ("lines short each", lines.clone(), 0, lines),
        ("^c, long", format!("\x03{long}"), 5000, long.clone()),
        (
            "line, long",
            format!("ls\r{long}"),
            5000,
            format!("ls\r{long}"),
        ),
        ("long, ^u", format!("{long}\x15short"), 0, "short".into()),
        ("^d, long", format!("a\x04{long}"), 5000, format!("a{long}")),
        ("one a terminal takes", under.clone(), 0, under),
        ("one it doesn't", over.clone(), most + 1, over),
        ("Backspace", "ab\x7fc".to_string(), 0, "ac".into()),
    ];
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        for (n, (_, typed, ..)) in cases.iter().enumerate() {
            let program = slow(dir.path(), "reader", &format!("p{n}"), "\\033[?2004h");
            assert!(app.open_pane_tab_in(&program, dir.path()));
            keys(&mut app, typed);
        }
        open_gate(dir.path());
        all_land(&mut app);
        for n in 0..cases.len() {
            is_up(dir.path(), &format!("p{n}"));
        }
        plain_waits_end(&mut app, dir.path());
        let mut held = Vec::new();
        for n in 0..cases.len() {
            held.push(tabs(&mut app).tabs()[n].pane.held_bytes());
        }
        let mut wrong = Vec::new();
        if held[3] == 5000 {
            let int = dir.path().join("p3.int");
            eventually("the interrupt to reach its program", || {
                pass(&mut app);
                int.exists()
            });
        }
        for (n, (what, _, waits, reads)) in cases.iter().enumerate() {
            if held[n] != *waits {
                wrong.push(format!("{what}: {} held, not {waits}", held[n]));
                continue;
            }
            go(dir.path(), &format!("p{n}"));
            is_raw(dir.path(), &format!("p{n}"));
            tabs(&mut app).switch_to(n);
            types(&mut app, ".");
            let read = read_to(&mut app, dir.path(), &format!("p{n}"), b".");
            // A terminal set raw hands on a `^d` that waits there: as it was typed
            // on macOS, as a NUL on Linux.
            let read = read.replace(['\x04', '\0'], "");
            if plain(&read) != plain(&format!("{reads}.")) {
                let (got, all) = (read.len(), reads.len() + 1);
                wrong.push(format!("{what}: read {got} bytes, not {all}"));
            }
        }
        end_all(&mut app);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

/// A program that sets its terminal raw and prints nothing gets its long line
/// though no output wakes the loop: a deadline does.
#[test]
fn a_terminal_set_raw_in_silence_is_seen() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = slow(dir.path(), "reader", "a", "");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        let typed = "0123456789".repeat(500) + ".";
        types(&mut app, &typed);
        open_gate(dir.path());
        all_land(&mut app);
        is_up(dir.path(), "a");
        plain_waits_end(&mut app, dir.path());
        assert_eq!(tabs(&mut app).tabs()[0].pane.held_bytes(), typed.len());
        go(dir.path(), "a");
        is_raw(dir.path(), "a");
        let pane = &tabs(&mut app).tabs()[0].pane;
        let (next, end) = (pane.held_until().unwrap(), pane.long_wait_ends().unwrap());
        assert!(next < end, "looked at again only as the long wait ends");
        let read = read_to(&mut app, dir.path(), "a", b".");
        end_all(&mut app);
        assert!(read == typed, "{} of {} read", read.len(), typed.len());
    });
}

/// Early lines that go by the line in the end are said to be cut, in one event however
/// many there are; short ones aren't.
#[test]
fn an_early_line_that_is_cut_is_said() {
    let long = "0123456789".repeat(500);
    for (typed, times) in [
        (format!("{long}\r{long}\r{long}"), 1),
        ("0123456789\r".repeat(500), 0),
    ] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = gated(dir.path());
            let program = slow(dir.path(), "reader", "a", "never");
            assert!(app.open_pane_tab_in(&program, dir.path()));
            keys(&mut app, &typed);
            open_gate(dir.path());
            all_land(&mut app);
            is_up(dir.path(), "a");
            tabs(&mut app).tabs_mut()[0]
                .pane
                .landed_earlier(Duration::from_secs(3600));
            app.state.events.take_pending();
            pass(&mut app);
            let holds = tabs(&mut app).active().holds_input();
            let flash = flash(&app);
            let events = app.state.events.take_pending();
            let said = events
                .iter()
                .filter(|e| e.text.contains("have cut"))
                .count();
            end(&mut app);
            assert!(!holds, "held past its wait");
            assert_eq!((said, flash.contains("cut")), (times, times > 0), "{flash}");
        });
    }
}

/// A key typed, a pass of the loop and a frame look at no more of what is held
/// when that is much.
#[test]
fn what_a_key_costs_doesnt_grow_with_what_is_held() {
    /// What is looked at for ten keys, each with a pass and its deadline, and a
    /// frame, `held` keys waiting in a tab of each kind.
    fn looks(kind: &str, held: usize) -> usize {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = gated(dir.path());
            let name = if kind == "behind lines" {
                "bash"
            } else {
                "reader"
            };
            let program = slow(dir.path(), name, "a", "");
            assert!(app.open_pane_tab_in(&program, dir.path()));
            if kind == "behind lines" {
                paste(&mut app, "one\ntwo\n");
            }
            types(&mut app, &"x".repeat(held));
            if kind != "starting" {
                open_gate(dir.path());
                all_land(&mut app);
                is_up(dir.path(), "a");
                // Till then a key costs less, however much is held.
                eventually("the tab to read what its jar had", || {
                    tabs(&mut app).active().host.replay_ended()
                });
            }
            pass(&mut app);
            let before = crate::pane::LOOKED_AT.get();
            for _ in 0..10 {
                types(&mut app, "y");
                pass(&mut app);
                tabs(&mut app).active().held_until();
            }
            drawn(&mut app);
            let looks = crate::pane::LOOKED_AT.get() - before;
            let waits = tabs(&mut app).active().held_bytes();
            open_gate(dir.path());
            all_land(&mut app);
            end(&mut app);
            assert!(waits >= held + 10, "premise: {kind}: {waits} wait");
            looks
        })
    }
    for kind in ["starting", "slow to set its terminal", "behind lines"] {
        let (few, many) = (looks(kind, 5000), looks(kind, 10_000));
        assert_eq!(few, many, "{kind}: at 5,000 held and at 10,000");
    }
}

/// What went of a line counts for what is typed behind it: each half is short.
#[test]
fn what_went_of_a_line_counts_for_the_rest_of_it() {
    let most = if cfg!(target_os = "macos") {
        1024
    } else {
        4096
    };
    let half = "h".repeat(most * 2 / 3);
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = slow(dir.path(), "reader", "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        let bytes = PaneInput::Bytes(format!("ls\n{half}").into_bytes());
        app.execute_pane_input(PaneTarget::Active, bytes, None, None);
        types(&mut app, &half);
        types(&mut app, ".");
        open_gate(dir.path());
        all_land(&mut app);
        is_up(dir.path(), "a");
        plain_waits_end(&mut app, dir.path());
        let held = tabs(&mut app).tabs()[0].pane.held_bytes();
        go(dir.path(), "a");
        is_raw(dir.path(), "a");
        types(&mut app, "x");
        tabs(&mut app).switch_to(0);
        pass(&mut app);
        types(&mut app, "!");
        let read = read_to(&mut app, dir.path(), "a", b"!");
        end_all(&mut app);
        assert_eq!(held, half.len() + 1, "all but the first half waits");
        assert_eq!(read.len(), format!("ls\n{half}{half}.!").len());
    });
}

/// A line typed on past what its terminal takes, once what was held of it has gone, is
/// said to be cut, once; not one typed when the terminal is raw.
#[test]
fn a_line_typed_on_past_what_its_terminal_takes_is_said() {
    let cuts = |app: &mut App| {
        let events = app.state.events.take_pending();
        events
            .iter()
            .filter(|e| e.text.contains("have cut"))
            .count()
    };
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = slow(dir.path(), "reader", "a", "");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        types(&mut app, &"h".repeat(WHOLE - 100));
        open_gate(dir.path());
        all_land(&mut app);
        is_up(dir.path(), "a");
        let pane = tabs(&mut app).active_mut();
        pane.landed_earlier(Duration::from_secs(2));
        eventually("what was held to go", || {
            pass(&mut app);
            !tabs(&mut app).active().holds_input()
        });
        let mut said = vec![cuts(&mut app)];
        // Up to the most, past it, and on.
        for more in [100, 1, 50] {
            types(&mut app, &"h".repeat(more));
            pass(&mut app);
            said.push(cuts(&mut app));
        }
        let flash = flash(&app);
        go(dir.path(), "a");
        is_raw(dir.path(), "a");
        keys(&mut app, "\x15");
        types(&mut app, &"r".repeat(WHOLE + 10));
        pass(&mut app);
        said.push(cuts(&mut app));
        end_all(&mut app);
        assert_eq!(said, [0, 0, 1, 0, 0], "{flash}");
        assert!(flash.contains("cut"), "{flash}");
    });
}

/// More early input than spyc's own queue takes at once waits in the tab for room
/// there, and all of it goes in order. The jar's slowness is a `SIGSTOP`.
#[test]
fn what_the_queue_has_no_room_for_waits_in_the_tab() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        // Each Enter stands alone in the queue, which takes 131,072 pieces.
        let letters = (b'a'..=b'z').cycle().map(char::from);
        let mut typed: String = letters.take(80_000).flat_map(|c| [c, '\r']).collect();
        typed.push('.');
        keys(&mut app, &typed);
        open_gate(dir.path());
        eventually("the tab to land", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        is_raw(dir.path(), "a");
        let jar = (tabs(&mut app).active().host.jar_facts().process.unwrap()).pid;
        let jar = Pid::from_raw(i32::try_from(jar).unwrap()).unwrap();
        kill_process(jar, Signal::STOP).unwrap();
        let pane = tabs(&mut app).active_mut();
        pane.landed_earlier(Duration::from_secs(3600));
        pass(&mut app);
        let waits = tabs(&mut app).active().held_bytes();
        kill_process(jar, Signal::CONT).unwrap();
        let read = read_to(&mut app, dir.path(), "a", b".");
        end(&mut app);
        assert!(waits > 0 && waits < typed.len(), "premise: {waits} wait");
        assert!(read == typed, "{} of {} read", read.len(), typed.len());
    });
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from((self.0 >> 11) % n as u64).unwrap()
    }
}

/// The most of a line that goes in though the program reads by the line: one that is
/// held and longer waits for its terminal.
const WHOLE: usize = if cfg!(target_os = "macos") {
    1000
} else {
    4000
};

/// How much of `typed` stands on the line being typed.
fn on_line(typed: &str) -> usize {
    typed.len() - typed.rfind('\n').map_or(0, |at| at + 1)
}

/// Type `text` and note it in `typed`. What the tab holds can go between any two keys,
/// as the wait ends or the jar answers, and from then on a key goes at once, as in any
/// terminal. So each is looked at by itself, and an Enter ends the line where more of it
/// would be cut.
fn key_by_key(app: &mut App, text: &str, typed: &mut String) {
    for c in text.chars() {
        let pane = tabs(app).active();
        let waits = pane.starting() || pane.holds_input();
        if !waits && c != '\r' && on_line(typed) >= 900 {
            keys(app, "\r");
            typed.push('\n');
        }
        keys(app, c.encode_utf8(&mut [0; 4]));
        typed.push(if c == '\r' { '\n' } else { c });
    }
}

/// `read`, a line's end as the program gets it whatever its terminal made of it,
/// and without a paste's marks.
fn plain(read: &str) -> String {
    let bare = read.replace("\x1b[200~", "").replace("\x1b[201~", "");
    bare.replace("\r\n", "\n").replace('\r', "\n")
}

/// One order of keys and pastes, the jar's start, the end of the short wait and
/// the terminal set raw each somewhere among them. What went wrong, if it did.
fn one_order(seed: u64) -> Option<String> {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut app = gated(dir.path());
        let name = ["reader", "bash"][rng.below(2)];
        let program = slow(dir.path(), name, "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        let steps = 14;
        let (starts, waited, raw) = (rng.below(steps), rng.below(steps), rng.below(steps + 1));
        let mut log = format!("{seed}: {name}, starts {starts}, waited {waited}, raw {raw};");
        let mut typed = String::new();
        for step in 0..steps {
            if step == starts {
                open_gate(dir.path());
                all_land(&mut app);
                is_up(dir.path(), "a");
            }
            if step == waited {
                tabs(&mut app).tabs_mut()[0]
                    .pane
                    .landed_earlier(Duration::from_secs(2));
            }
            if step == raw {
                go(dir.path(), "a");
            }
            let (starting, holds) = {
                let pane = tabs(&mut app).active();
                (pane.starting(), pane.holds_input())
            };
            let guarded = starting || holds;
            let much = if guarded {
                [3, 400, 1500][rng.below(3)]
            } else {
                60
            };
            if !guarded && on_line(&typed) + 80 > 900 {
                keys(&mut app, "\r");
                typed.push('\n');
            }
            let mut text = format!("<{step}");
            while text.len() < much {
                text.push(char::from(b'a' + u8::try_from(rng.below(26)).unwrap()));
            }
            text.push('>');
            let what = rng.below(5);
            let _ = write!(log, " {step}:{what}x{}", text.len());
            // A paste goes as one, so its line is whole only if nothing can let it go
            // meanwhile (no program yet, or a line that waits for the terminal), or if
            // it is short enough. Any other is typed.
            let stands = on_line(&typed);
            let whole = starting || (holds && stands > WHOLE) || stands + text.len() <= WHOLE;
            match what {
                0 if whole => {
                    paste(&mut app, &text);
                    typed += &text;
                }
                1 if guarded && whole => {
                    text = text.replace('a', "\n");
                    paste(&mut app, &text);
                    typed += &text;
                }
                2 => key_by_key(&mut app, &(text + "\r"), &mut typed),
                _ => key_by_key(&mut app, &text, &mut typed),
            }
            pass(&mut app);
        }
        go(dir.path(), "a");
        is_raw(dir.path(), "a");
        types(&mut app, "!");
        let mut sent = false;
        // It is the last to come: what isn't there by then was lost.
        let mut patience = crate::patience::Patience::new("the last key to be read");
        let mut read = String::new();
        while !read.ends_with('!') {
            pass(&mut app);
            // Lines behind a command wait for the prompt after it, which this shell
            // never comes to: the chord sends them, once the tab says it holds them,
            // which isn't before it has read its jar's replay.
            if !sent && tabs(&mut app).active().lines_held().is_some() {
                app.send_held_lines();
                sent = true;
            }
            read = plain(&std::fs::read_to_string(dir.path().join("a")).unwrap_or_default());
            let pane = tabs(&mut app).active();
            patience.tick(|| {
                let (holds, lines) = (pane.held_bytes(), pane.lines_held());
                let (got, all) = (read.len(), typed.len() + 1);
                format!("{log}: {got} of {all} read, {holds} held, {lines:?}")
            });
            std::thread::sleep(Duration::from_millis(20));
        }
        end(&mut app);
        let same = read.bytes().zip(typed.bytes()).take_while(|(a, b)| a == b);
        let same = same.count();
        (read != format!("{typed}!")).then(|| {
            let (all, got) = (typed.len() + 1, read.len());
            format!("{log}: {got} of {all} bytes read, the first {same} as typed")
        })
    })
}

/// Keys and pastes typed early arrive whole and in order, whenever among them the
/// program starts and sets its terminal. `SPYC_SLOW_ORDERS` orders from
/// `SPYC_SLOW_FROM`.
#[test]
fn random_orders_at_a_slow_program_lose_nothing() {
    let number = |name: &str, or| std::env::var(name).map_or(or, |n| n.parse().unwrap());
    let from = number("SPYC_SLOW_FROM", 1);
    let orders = from..from + number("SPYC_SLOW_ORDERS", 6);
    let wrong: Vec<String> = orders.filter_map(one_order).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
