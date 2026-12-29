//! What is typed, pasted and done with the mouse at a real `spyc attach`: to spyc,
//! and through it to the program in a tab.

use super::screen::shown;
use super::tied::open_tab;
use super::*;

const SIZE: (usize, usize) = (30, 100);

/// What a tab's program prints first, at its top left.
const TOP: &str = "TOP-LEFT";

/// Where `what` begins on `term`'s screen: its row and column, from 1.
fn place_of(term: &Attached, what: &str) -> (usize, usize) {
    let mut place = None;
    patience::until_seen(
        &format!("{what} on the screen"),
        Duration::from_millis(50),
        || {
            let screen = shown(&term.text(), SIZE);
            place = screen.lines().enumerate().find_map(|(row, line)| {
                let col = line[..line.find(what)?].chars().count();
                Some((row + 1, col + 1))
            });
            place.is_some()
        },
        || shown(&term.text(), SIZE),
    );
    place.unwrap()
}

/// The report of button `code` at `(row, col)`, `M` as it goes down.
fn mouse(code: u8, (row, col): (usize, usize), end: char) -> Vec<u8> {
    format!("\x1b[<{code};{col};{row}{end}").into_bytes()
}

/// A session and a terminal attached to it, spyc drawn and hearing the mouse.
fn attached(dirs: &Dirs) -> (Jar, Attached) {
    let jar = session(dirs, NAME);
    let term = Attached::start(dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    term.wait_for("the mouse asked for", "\x1b[?1006h");
    (jar, term)
}

#[test]
fn keys_a_paste_and_the_mouse_reach_spyc_through_the_client() {
    let dirs = Dirs::new();
    for name in ["alpha", "middle", "zeta"] {
        std::fs::write(dirs.project.join(name), "").unwrap();
    }
    let (_jar, mut term) = attached(&dirs);
    eventually("the first file", || dirs.context_shows("alpha"));
    term.type_keys(b"G");
    eventually("a key to go to the last file", || {
        dirs.context_shows("zeta")
    });
    let middle = place_of(&term, "middle");
    term.type_keys(&mouse(0, middle, 'M'));
    term.type_keys(&mouse(0, middle, 'm'));
    eventually("a click to go to its file", || dirs.context_shows("middle"));
    term.type_keys(b"/\x1b[200~alph\x1b[201~\r");
    patience::until_seen(
        "a pasted search to go to its file",
        Duration::from_millis(50),
        || dirs.context_shows("alpha"),
        || shown(&term.text(), SIZE),
    );
    term.quit_spyc();
}

/// A tab whose program asks for pastes marked and for the mouse, and keeps what it
/// reads in the file given back.
fn listening_tab(dirs: &Dirs, term: &Attached) -> (EndTabJar, PathBuf) {
    let at = |name: &str| dirs.root.path().join(name);
    let (go, out, script) = (at("go"), at("read"), at("tab.sh"));
    std::fs::write(&go, "").unwrap();
    let asks = format!("\\033[?2004h\\033[?1000h\\033[?1006h{TOP}");
    let program = test_programs::asks_once_let_and_copies_to(&go, &asks, &out);
    std::fs::write(&script, program).unwrap();
    let tab = open_tab(dirs, term, &format!("sh {}", script.display()));
    (tab, out)
}

#[test]
fn keys_a_paste_and_the_mouse_reach_a_tabs_program_through_the_client() {
    let dirs = Dirs::new();
    let (_jar, term) = attached(&dirs);
    let (_tab, out) = listening_tab(&dirs, &term);
    let (row, col) = place_of(&term, TOP);
    let mut wanted = Vec::new();
    let mut gets = |what: &str, typed: &[u8], read: &[u8]| {
        term.type_keys(typed);
        wanted.extend_from_slice(read);
        let has = || std::fs::read(&out).unwrap_or_default();
        patience::until_seen(
            &format!("the program to read {what}"),
            Duration::from_millis(50),
            || has().len() >= wanted.len(),
            || format!("it read {:?}", String::from_utf8_lossy(&has())),
        );
        let (has, wanted) = (has(), String::from_utf8_lossy(&wanted));
        assert_eq!(String::from_utf8_lossy(&has), wanted, "{what}");
    };
    gets("letters and Enter", b"jk:q\r", b"jk:q\r");
    gets("an arrow", b"\x1b[A", b"\x1b[A");
    // As a terminal with the keyboard flag that spyc pushed sends them.
    gets("^c and Esc", b"\x1b[99;5u\x1b[27u", b"\x03\x1b");
    // More than the client reads at once, a detach key and a quit in it.
    let lines: Vec<String> = (0..500).map(|n| format!("line {n:03}\x1c:q")).collect();
    let paste = format!("\x1b[200~{}\x1b[201~", lines.join("\r"));
    assert!(paste.len() > 4096, "premise");
    gets("a paste", paste.as_bytes(), paste.as_bytes());
    // The program hears where in its own window the mouse is.
    let (place, own) = ((row + 1, col + 4), (2, 5));
    for (what, code, end) in [("a press", 0, 'M'), ("its release", 0, 'm')] {
        gets(what, &mouse(code, place, end), &mouse(code, own, end));
    }
    gets("the wheel", &mouse(65, place, 'M'), &mouse(65, own, 'M'));
}
