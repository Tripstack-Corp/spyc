//! #2617: what is typed as a terminal attaches, while spyc sets that terminal
//! up, reaches spyc whole. What was typed before a program takes the terminal
//! (`$`) reaches neither that program nor spyc.

use super::*;

/// The input reader about to look for a key, and spyc having asked it to leave
/// the terminal be.
const LOOKS: &str = "input.looks";
const PARKS: &str = "input.parks";
/// A program about to take the terminal, the input reader not yet asked.
const TAKES: &str = "foreground.parks";

/// A session whose spyc stops at each point named above once the test has made
/// its FIFO, in the directory given back, and traces its keys.
fn session_that_stops(dirs: &Dirs) -> (Jar, PathBuf) {
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    let points = [LOOKS, PARKS, TAKES].join(",");
    let jar = Jar::start_env(
        dirs,
        session_socket(dirs, NAME),
        &[
            ("SPYC_KEY_TRACE", Path::new("1")),
            ("SPYC_PAUSE", Path::new(&points)),
            ("SPYC_PAUSE_DIR", &pause),
        ],
    );
    jar.wait_for_spyc();
    (jar, pause)
}

/// The input reader held before its next look, which a window's change brings.
fn hold_the_reader(jar: &Jar, pause: &Path) -> spyc_jar::pause::Gate {
    own_jar::fifo(pause, LOOKS);
    send_signal(spyc_of(jar), rustix::process::Signal::WINCH);
    held_at(pause.join(LOOKS))
}

/// The keys spyc has taken in, in order, once `last` is one.
fn taken_until(dirs: &Dirs, last: &str) -> Vec<String> {
    let codes = || {
        let keys = late_reply::traced_keys(dirs).into_iter();
        keys.filter_map(|line| {
            if line.contains("RX paste") {
                return Some("a paste".to_string());
            }
            let code = line.split("code=").nth(1)?;
            Some(code.split(" mods=").next()?.trim().to_string())
        })
        .collect::<Vec<_>>()
    };
    patience::until_seen(
        "spyc to take the last key in",
        Duration::from_millis(50),
        || codes().iter().any(|k| k == last),
        || format!("{:?}", codes()),
    );
    codes()
}

/// Until spyc has drawn on `terminal` as it set it up.
fn drawn(terminal: &Terminal) {
    let at_least = |text: &str| {
        text.rfind(ALT_SCREEN)
            .is_some_and(|at| text[at..].contains(NAME))
    };
    eventually("spyc to draw on the terminal", || {
        at_least(&terminal.text())
    });
}

/// The time what a terminal typed has to get to spyc's own: it paces the keys,
/// and decides nothing.
fn typed(terminal: &Terminal, keys: &[u8]) {
    terminal.type_keys(keys);
    std::thread::sleep(Duration::from_millis(300));
}

/// Keys the input reader took in one read as spyc asked it to leave the
/// terminal be, to set the one that attached up: it passed the first on and
/// dropped the rest.
#[test]
fn keys_read_as_a_terminal_attaches_are_all_kept() {
    let dirs = Dirs::new();
    let (jar, pause) = session_that_stops(&dirs);
    let first = Terminal::attach(&jar, (30, 100), KITTY);
    drawn(&first);
    let looks = hold_the_reader(&jar, &pause);
    own_jar::fifo(&pause, PARKS);
    first.close();
    eventually("the first terminal to have let go", || {
        jar.described("owner").is_some_and(|o| o != "connected")
    });
    let second = Terminal::attach(&jar, (30, 100), KITTY);
    let parks = held_at(pause.join(PARKS));
    typed(&second, b"jkjkj");
    drop(looks);
    drop(parks);
    drawn(&second);
    second.type_keys(b"G");
    let keys = taken_until(&dirs, "Char('G')");
    let wanted = ["j", "k", "j", "k", "j", "G"].map(|c| format!("Char('{c}')"));
    assert_eq!(keys, wanted, "keys typed as the terminal attached are lost");
}

/// `KITTY`, with keys typed as spyc waits for its last answer (DA1's).
const TYPES_FIRST: &[(&[u8], &[u8])] = &[
    KITTY[0],
    KITTY[1],
    (KITTY[2].0, b"jk\x1b[B\r\x1b[200~G G\x1b[201~\x1b[?62;22c"),
    KITTY[5],
];

/// Keys and a paste that come before a terminal's answers have all come.
#[test]
fn keys_typed_before_a_terminals_last_answer_are_kept() {
    let dirs = Dirs::new();
    let (jar, _) = session_that_stops(&dirs);
    let terminal = Terminal::attach(&jar, (30, 100), TYPES_FIRST);
    drawn(&terminal);
    terminal.type_keys(b"G");
    let keys = taken_until(&dirs, "Char('G')");
    let wanted = [
        "Char('j')",
        "Char('k')",
        "Down",
        "Enter",
        "a paste",
        "Char('G')",
    ];
    assert_eq!(keys, wanted, "keys typed as the terminal attached are lost");
}

/// `KITTY`, with `$` and then more typed before the last answer.
const TYPES_SHELL_AND_MORE: &[(&[u8], &[u8])] = &[
    KITTY[0],
    KITTY[1],
    (KITTY[2].0, b"$:q\r\x1b[200~G G\x1b[201~\x1b[?62;22c"),
    KITTY[5],
];

/// What is typed straight on behind `$`, as the terminal attaches, waits in
/// the loop's channel as the shell starts, and is dropped with the rest.
#[test]
fn what_was_typed_behind_a_shell_as_a_terminal_attaches_is_dropped() {
    let dirs = Dirs::new();
    let (jar, _) = session_that_stops(&dirs);
    let terminal = Terminal::attach(&jar, (30, 100), TYPES_SHELL_AND_MORE);
    dropped_behind_a_shell(&dirs, &jar, &terminal);
}

/// The same typed in one go at a terminal long attached.
#[test]
fn what_was_typed_behind_a_shell_in_one_go_is_dropped() {
    let dirs = Dirs::new();
    let (jar, _) = session_that_stops(&dirs);
    let terminal = Terminal::attach(&jar, (30, 100), KITTY);
    drawn(&terminal);
    terminal.type_keys(b"$:q\r\x1b[200~G G\x1b[201~");
    dropped_behind_a_shell(&dirs, &jar, &terminal);
}

fn dropped_behind_a_shell(dirs: &Dirs, jar: &Jar, terminal: &Terminal) {
    let spyc = spyc_of(jar);
    terminal.wait_for("the `$` shell", "spyc subshell");
    terminal.type_keys(b"exit\r");
    terminal.type_keys(b"G");
    eventually("spyc to take `G` in, or to end", || {
        let keys = late_reply::traced_keys(dirs);
        !runs(spyc) || keys.iter().any(|k| k.contains("Char('G')"))
    });
    assert!(runs(spyc), "what was typed behind `$` quit spyc");
    assert_eq!(
        taken_until(dirs, "Char('G')"),
        ["Char('$')", "Char('G')"],
        "what was typed behind `$` came back as spyc's"
    );
}

/// What was typed before a program takes the terminal goes to neither: the
/// `$` shell doesn't run it, and once it ends spyc doesn't take it as its own
/// commands.
#[test]
fn what_was_typed_before_a_program_takes_the_terminal_is_dropped() {
    typed_before_a_program(false);
}

/// The same with the window's change told of as the keys are, which leaves
/// them unread in the terminal (#2574), where the shell found them.
#[test]
fn what_was_typed_as_the_window_changed_before_a_program_is_dropped() {
    typed_before_a_program(true);
}

fn typed_before_a_program(window_changes: bool) {
    let dirs = Dirs::new();
    let (jar, pause) = session_that_stops(&dirs);
    let terminal = Terminal::attach(&jar, (30, 100), KITTY);
    drawn(&terminal);
    let (before, after) = (dirs.root.path().join("F"), dirs.root.path().join("G"));
    own_jar::fifo(&pause, TAKES);
    terminal.type_keys(b"$");
    let takes = held_at(pause.join(TAKES));
    let looks = hold_the_reader(&jar, &pause);
    if window_changes {
        send_signal(spyc_of(&jar), rustix::process::Signal::WINCH);
    }
    typed(
        &terminal,
        format!("j:>{}\r:q\r", before.display()).as_bytes(),
    );
    own_jar::fifo(&pause, PARKS);
    drop(takes);
    let parks = held_at(pause.join(PARKS));
    drop(looks);
    drop(parks);
    terminal.wait_for("the `$` shell", "spyc subshell");
    terminal.type_keys(format!(">{}\rexit\r", after.display()).as_bytes());
    eventually("the shell to run what is typed into it", || after.exists());
    assert!(
        !before.exists(),
        "the program was given what came before it"
    );
    let spyc = spyc_of(&jar);
    terminal.type_keys(b"G");
    let mut keys = taken_until(&dirs, "Char('G')");
    // The first of them may have been read before spyc asked the reader to stop.
    keys.retain(|k| k != "Char('j')");
    assert_eq!(
        keys,
        ["Char('$')", "Char('G')"],
        "what was typed before the program came back as spyc's"
    );
    assert!(runs(spyc), "what was typed before the program quit spyc");
}
