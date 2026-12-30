//! A checker's questions of a program that is slow to set its terminal, or
//! never does: what waits for it, for how long, what that costs, and whether
//! all of it comes.

use super::super::held_lines::flash;
use super::*;
use crate::test_programs::held_until;
use std::time::{Duration, Instant};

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
    // What is typed, how much of it still waits after the short wait, and what
    // the program reads: an Enter is a newline till the terminal is raw.
    let cases = [
        ("short", "short".to_string(), 0, "short".to_string()),
        ("a long line", long.clone(), 5000, long.clone()),
        (
            "lines short each",
            lines.clone(),
            0,
            lines.replace('\r', "\n"),
        ),
        ("^c, long", format!("\x03{long}"), 5000, long.clone()),
        (
            "line, long",
            format!("ls\r{long}"),
            5000,
            format!("ls\n{long}"),
        ),
        ("long, ^u", format!("{long}\x15short"), 0, "short".into()),
        ("^d, long", format!("a\x04{long}"), 5000, format!("a{long}")),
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
        let mut wrong = String::new();
        if held[3] == 5000 {
            let int = dir.path().join("p3.int");
            eventually("the interrupt to reach its program", || {
                pass(&mut app);
                int.exists()
            });
        }
        for (n, (what, _, waits, reads)) in cases.iter().enumerate() {
            if held[n] != *waits {
                wrong += &format!("{what}: {} held, not {waits}\n", held[n]);
                continue;
            }
            go(dir.path(), &format!("p{n}"));
            is_raw(dir.path(), &format!("p{n}"));
            tabs(&mut app).switch_to(n);
            types(&mut app, ".");
            let read = read_to(&mut app, dir.path(), &format!("p{n}"), b".");
            if read != format!("{reads}.") {
                wrong += &format!(
                    "{what}: read {} bytes, not {}\n",
                    read.len(),
                    reads.len() + 1
                );
            }
        }
        end_all(&mut app);
        assert!(wrong.is_empty(), "{wrong}");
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
        eventually("its deadline to come", || Instant::now() >= next);
        let read = read_to(&mut app, dir.path(), "a", b".");
        end_all(&mut app);
        assert!(read == typed, "{} of {} read", read.len(), typed.len());
    });
}

/// Early lines that go by the line in the end are said to be cut, once however
/// many there are; short ones aren't.
#[test]
fn an_early_line_that_is_cut_is_said_once() {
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
