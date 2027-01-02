//! The programs that take the terminal of an attached session: the pager's `p` and
//! `v`, `;` and `$`. In the terminal that started them, and across a window closed
//! and a detach, each as a user would go on with it.

use super::attached_ways_out::{Window, is_as_it_was, let_go};
use super::*;

/// One way to run a program, the test's own but for `$`'s shell.
struct Way {
    keys: &'static [u8],
    /// What shows that the program has the terminal.
    up: &'static str,
    /// A line it is typed, and its answer.
    line: fn(&str) -> (String, String),
    /// What ends it and brings spyc back.
    end: &'static [u8],
}

fn echoed(word: &str) -> (String, String) {
    (format!("{word}\r"), format!("got={word}"))
}

/// The answer isn't what the terminal echoes of the line.
fn computed(word: &str) -> (String, String) {
    (format!("echo {word}-$((6*7))\r"), format!("{word}-42"))
}

const WAYS: [(&str, Way); 4] = [
    (
        "p",
        Way {
            keys: b"p",
            up: "PAGES notes.txt",
            line: echoed,
            end: b"\x04",
        },
    ),
    (
        "v",
        Way {
            keys: b"v",
            up: "EDITS notes.txt",
            line: echoed,
            end: b"\x04",
        },
    ),
    (
        ";",
        Way {
            keys: b";edits notes.txt\r",
            // spyc draws it, each word by itself.
            up: "EDITS",
            line: echoed,
            end: b"\x04",
        },
    ),
    (
        "$",
        Way {
            keys: b"$",
            up: "spyc subshell",
            line: computed,
            end: b"exit\r",
        },
    ),
];

/// A session with a file to page and edit, by programs that name it and answer
/// each line, until their input ends.
fn session_with_programs(dirs: &Dirs) -> Jar {
    std::fs::write(dirs.project.join("notes.txt"), "the notes\n").unwrap();
    let at = |name: &str| dirs.root.path().join(name);
    for (name, says) in [("pages", "PAGES"), ("edits", "EDITS")] {
        // Its name spelled apart, so the command line doesn't show it.
        let (first, rest) = says.split_at(2);
        fork_lock::write_program(
            at(name),
            format!(
                "#!/bin/sh\necho {first}''{rest} \"${{1##*/}}\" || exit 1\n{}\n",
                test_programs::echoes_lines()
            ),
        )
        .unwrap();
    }
    let path = format!("{}:/usr/bin:/bin", dirs.root.path().display());
    keep_token(dirs, NAME);
    let jar = Jar::start_env(
        dirs,
        session_socket(dirs, NAME),
        &[
            ("PAGER", &at("pages")),
            ("EDITOR", &at("edits")),
            ("PATH", Path::new(&path)),
        ],
    );
    jar.wait_for_spyc();
    eventually("the file under the cursor", || {
        dirs.context_shows("notes.txt")
    });
    jar
}

/// Wait for `term` to be sent `needle` after `from`.
fn wait_from(term: &Attached, from: usize, what: &str, needle: &str) {
    patience::until_seen(
        what,
        Duration::from_millis(50),
        || term.text()[from..].contains(needle),
        || format!("the terminal showed since:\n{:?}", &term.text()[from..]),
    );
}

/// `term` types `word` to the program, which answers it.
fn answers(term: &Attached, name: &str, way: &Way, word: &str) {
    let from = term.text().len();
    let (typed, answer) = (way.line)(word);
    term.type_keys(typed.as_bytes());
    wait_from(
        term,
        from,
        &format!("the program of `{name}` to answer"),
        &answer,
    );
}

/// End the program: spyc is on `term` again, and quits when told to.
fn ends_in_spyc(mut term: Attached, name: &str, way: &Way) {
    let mut from = term.text().len();
    term.type_keys(way.end);
    if name == ";" {
        // The program's last screen stays until a key.
        wait_from(
            &term,
            from,
            "the end of `;`'s program",
            "[the program has ended",
        );
        from = term.text().len();
        term.type_keys(b" ");
    }
    // An edit goes back to the pager, which has the first line of the file.
    let back = if name == "v" { "the notes" } else { NAME };
    wait_from(&term, from, &format!("spyc back after `{name}`"), back);
    if name == "v" {
        term.type_keys(b"q");
    }
    term.quit_spyc();
    is_as_it_was(&term, &format!("a quit after `{name}`"));
}

/// Open the file's pager for the two ways that start there.
fn before(term: &Attached, name: &str) {
    if matches!(name, "p" | "v") {
        term.type_keys(b"\r");
        term.wait_for("the file's pager", "the notes");
    }
}

#[test]
fn a_program_run_in_an_attached_session_has_its_terminal_and_gives_it_back() {
    for (name, way) in WAYS {
        let dirs = Dirs::new();
        let _jar = session_with_programs(&dirs);
        let term = Attached::start(&dirs, &["attach", NAME]);
        term.wait_drawn(NAME);
        before(&term, name);
        term.type_keys(way.keys);
        term.wait_for(&format!("the program of `{name}`"), way.up);
        answers(&term, name, &way, "one");
        ends_in_spyc(term, name, &way);
    }
}

/// The program is there in the next terminal, reads what is typed at it, and gives
/// that terminal back to spyc, which sets it up.
fn goes_on_in_another_terminal(leave: impl Fn(Window)) {
    for (name, way) in WAYS {
        let dirs = Dirs::new();
        let jar = session_with_programs(&dirs);
        let first = Window::attach(&dirs);
        if matches!(name, "p" | "v") {
            first.type_keys(b"\r");
            first.wait_for("the file's pager", "the notes");
        }
        first.type_keys(way.keys);
        first.wait_for(&format!("the program of `{name}`"), way.up);
        let spyc = spyc_of(&jar);
        leave(first);
        eventually("the jar to have let the terminal go", || {
            jar.described("owner_pid").as_deref() == Some("")
        });

        let next = Attached::start(&dirs, &["attach", NAME]);
        let pid = next.child.process_id().unwrap().to_string();
        eventually("the next terminal to be attached", || {
            jar.described("owner_pid").as_deref() == Some(pid.as_str())
        });
        assert_eq!(spyc_of(&jar), spyc, "`{name}`: another spyc runs");
        answers(&next, name, &way, "two");
        ends_in_spyc(next, name, &way);
    }
}

#[test]
fn a_program_goes_on_in_the_next_terminal_after_its_window_closed() {
    goes_on_in_another_terminal(Window::close);
}

#[test]
fn a_program_goes_on_in_the_next_terminal_after_a_detach() {
    goes_on_in_another_terminal(|window| {
        window.type_keys(&[0x1c]);
        window.wait_for("the detach said", "[detached]");
    });
}

/// `;`'s program is in a window of spyc's own, so spyc sees the terminal go and
/// draws the program's screen on the next.
#[test]
fn the_screen_of_a_program_run_by_a_semicolon_is_on_the_next_terminal() {
    let dirs = Dirs::new();
    let jar = session_with_programs(&dirs);
    let window = Window::attach(&dirs);
    window.type_keys(b";edits notes.txt\r");
    window.wait_for("the program", "EDITS");
    window.close();
    let_go(&dirs, &jar);
    let next = Attached::start(&dirs, &["attach", NAME]);
    next.wait_for("the program's screen", "EDITS");
}
