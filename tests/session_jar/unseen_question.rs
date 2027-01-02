//! A question up while no terminal is attached, and the keys typed as the next
//! one attaches, which spyc keeps (#2617): they were typed before that
//! terminal showed the question, and answer nothing.

use super::*;

/// What a terminal answers, `j` typed before its last answer (DA1's).
const TYPES_J: &[(&[u8], &[u8])] = &[KITTY[0], KITTY[1], (KITTY[2].0, b"j\x1b[?62;22c"), KITTY[5]];

/// What spyc asks of a script that runs on, and says of one it stopped.
pub const ASKS: &str = "keep waiting?";
pub const STOPPED: &str = "cancelled";

fn drawn(terminal: &Terminal) {
    eventually("spyc to draw on the terminal", || {
        let text = terminal.text();
        text.rfind(ALT_SCREEN)
            .is_some_and(|at| text[at..].contains(NAME))
    });
}

/// A session with a script that never ends, started from its first terminal,
/// `more` in its spyc's environment.
pub fn session_with_a_script(dirs: &Dirs, more: &[(&str, &Path)]) -> (Jar, Terminal) {
    let config = dirs.config.join("spyc");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("init.lua"),
        "spyc.command('spin', function() while true do end end)\n",
    )
    .unwrap();
    let env = [&[("SPYC_KEY_TRACE", Path::new("1"))], more].concat();
    let jar = Jar::start_env(dirs, session_socket(dirs, NAME), &env);
    jar.wait_for_spyc();
    let first = Terminal::attach(&jar, (30, 100), KITTY);
    drawn(&first);
    first.type_keys(b":spin\r");
    eventually("spyc to take the command in", || {
        let keys = late_reply::traced_keys(dirs);
        keys.iter().any(|k| k.contains("code=Enter"))
    });
    (jar, first)
}

pub fn let_go(jar: &Jar) -> bool {
    jar.described("owner").is_some_and(|o| o != "connected")
}

/// `j` typed as the next terminal attaches leaves the question up, and typed
/// once it is on the screen answers it.
fn only_a_key_typed_once_it_shows_answers(jar: &Jar) {
    let second = Terminal::attach(jar, (30, 100), TYPES_J);
    drawn(&second);
    eventually("the question, or what became of it", || {
        let text = second.text();
        text.contains(ASKS) || text.contains(STOPPED)
    });
    let text = second.text();
    assert!(
        text.contains(ASKS) && !text.contains(STOPPED),
        "a key typed before this terminal showed the question answered it:\n{text:?}"
    );
    second.type_keys(b"j");
    second.wait_for("the answer to be taken", STOPPED);
}

/// The question comes up after the terminal has gone.
#[test]
fn a_question_no_terminal_has_shown_isnt_answered_by_a_key_typed_early() {
    let dirs = Dirs::new();
    let (jar, first) = session_with_a_script(&dirs, &[]);
    first.tx.close();
    eventually("the first terminal to have let go", || let_go(&jar));
    // It comes a second after the script began, and nothing outside spyc says
    // so: it draws nothing with no terminal. This paces the test and decides
    // nothing: with no question up yet, `j` can answer none.
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        !first.text().contains(ASKS),
        "premise: the first terminal never showed the question"
    );
    only_a_key_typed_once_it_shows_answers(&jar);
}

/// The question was on the last terminal, whoever was at it.
#[test]
fn a_question_the_last_terminal_showed_isnt_answered_by_a_key_typed_early() {
    let dirs = Dirs::new();
    let (jar, first) = session_with_a_script(&dirs, &[]);
    first.wait_for("the question", ASKS);
    first.close();
    eventually("the first terminal to have let go", || let_go(&jar));
    only_a_key_typed_once_it_shows_answers(&jar);
}
