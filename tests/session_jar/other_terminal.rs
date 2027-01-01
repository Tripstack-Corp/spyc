//! #1864, #2234: a session started in one terminal and attached to from
//! another is drawn on that one as what it is, by a real `spyc attach`
//! there: its tmux or none, its image protocol, its colours.

use super::shells_own::has_its_own;
use super::*;

/// The start of a DCS tmux passes on to the terminal outside it.
const TMUX_WRAP: &str = "\x1bPtmux;";

/// Whether `text` draws in 24-bit colour. The one spyc asks the terminal
/// back draws nothing.
fn draws_24bit(text: &str) -> bool {
    let drawn = text.replace("\x1b[38;2;1;2;3m", "");
    ["\x1b[38;2;", "\x1b[48;2;"]
        .iter()
        .any(|c| drawn.contains(c))
}

/// spyc in its own jar in a session started from a terminal `vars` tell of,
/// with nothing but an image in its project.
fn session_from(dirs: &Dirs, vars: &[(&str, &str)]) -> Jar {
    session_given(dirs, vars, &[])
}

/// [`session_from`], its spyc started with `args`.
fn session_given(dirs: &Dirs, vars: &[(&str, &str)], args: &[&str]) -> Jar {
    image::RgbImage::from_pixel(16, 16, image::Rgb([200, 30, 30]))
        .save(dirs.project.join(PICTURE))
        .unwrap();
    let vars: Vec<(&str, &Path)> = vars.iter().map(|(k, v)| (*k, Path::new(*v))).collect();
    keep_token(dirs, NAME);
    let jar = Jar::start_spyc(dirs, session_socket(dirs, NAME), &[], &vars, args);
    jar.wait_for_spyc();
    eventually("spyc to have its picture under the cursor", || {
        dirs.context_shows(PICTURE)
    });
    jar
}

const PICTURE: &str = "picture.png";

/// `spyc attach` from a terminal `vars` tell of, once it shows the session.
fn attach_from(dirs: &Dirs, vars: &[(&str, &str)]) -> Attached {
    let vars: Vec<(&str, &Path)> = vars.iter().map(|(k, v)| (*k, Path::new(*v))).collect();
    let terminal = Attached::start_env(dirs, &["attach"], &vars);
    terminal.wait_drawn(PICTURE);
    terminal
}

/// What `terminal` was sent since spyc last set it up.
fn since_set_up(terminal: &Attached) -> String {
    let text = terminal.text();
    let at = text.rfind(ALT_SCREEN).unwrap();
    text[at..].to_string()
}

/// The `COLORTERM` a program that takes the terminal gets: the `$` shell's.
/// `;` runs in a pane of spyc's own, which says its own.
fn colorterm_of_a_program(terminal: &Attached) -> String {
    terminal.type_keys(b"$");
    terminal.wait_for("the `$` shell", "spyc subshell");
    terminal.type_keys(b"echo \"got[$COLORTERM]got\"\r");
    // The terminal echoes the command line too, with its `$`.
    let shown = |text: &str| {
        text.split("got[")
            .skip(1)
            .filter_map(|rest| rest.split_once("]got"))
            .map(|(value, _)| value.to_string())
            .find(|value| !value.contains(['$', '\x1b']))
    };
    let mut patience = patience::Patience::new("the foreground program to say its COLORTERM");
    loop {
        if let Some(value) = shown(&terminal.text()) {
            return value;
        }
        patience.tick(|| format!("the terminal showed:\n{:?}", terminal.text()));
        std::thread::sleep(READ_POLL);
    }
}

/// Started in iTerm2 inside tmux, drawn in truecolor; attached to from a
/// 256-colour terminal that is neither.
#[test]
fn a_session_from_iterm2_in_tmux_is_drawn_on_a_plain_terminal_as_plain() {
    let dirs = Dirs::new();
    let _jar = session_from(
        &dirs,
        &[
            ("TERM_PROGRAM", "iTerm.app"),
            ("TMUX", "/tmp/tmux-0/default,1,0"),
            ("COLORTERM", "truecolor"),
        ],
    );
    let terminal = attach_from(&dirs, &[]);
    terminal.wait_for("the title", "\x1b]2;");
    terminal.type_keys(b"\r");
    let drawn = |text: &str| text.contains("a=T,U=1") || text.contains("]1337;File=");
    eventually("the picture", || drawn(&since_set_up(&terminal)));
    let text = since_set_up(&terminal);
    let mut wrong = Vec::new();
    if text.contains(TMUX_WRAP) {
        wrong.push("wrapped for the first terminal's tmux");
    }
    if text.contains("]1337;File=") {
        wrong.push("a picture in iTerm2's protocol");
    }
    if draws_24bit(&text) {
        wrong.push("24-bit colour");
    }
    terminal.type_keys(b"q");
    let colorterm = colorterm_of_a_program(&terminal);
    if !colorterm.is_empty() {
        wrong.push("a program told COLORTERM of the first terminal");
    }
    assert!(
        wrong.is_empty(),
        "{wrong:?}; the terminal was sent {text:?}"
    );
}

/// The other way: started in a 256-colour terminal outside tmux, attached to
/// from inside tmux, which says it draws truecolor.
#[test]
fn a_session_from_a_plain_terminal_is_drawn_in_tmux_as_tmux() {
    let dirs = Dirs::new();
    let _jar = session_from(&dirs, &[]);
    let terminal = attach_from(
        &dirs,
        &[
            ("TERM", "tmux-256color"),
            ("TERM_PROGRAM", "tmux"),
            ("TMUX", "/tmp/tmux-0/default,1,0"),
            ("COLORTERM", "truecolor"),
        ],
    );
    terminal.wait_for("a title", "]2;");
    terminal.type_keys(b"\r");
    terminal.wait_for("the picture", "a=T,U=1");
    let text = since_set_up(&terminal);
    let mut wrong = Vec::new();
    if !text.contains("\x1bPtmux;\x1b\x1b]2;") {
        wrong.push("a title tmux keeps to itself");
    }
    if !text.contains("\x1bPtmux;\x1b\x1b_Gi=31") {
        wrong.push("the image question asked of tmux, not the terminal outside");
    }
    if !text.contains("\x1bPtmux;\x1b\x1b_Gq=2") {
        wrong.push("a picture tmux keeps to itself");
    }
    if !draws_24bit(&text) {
        wrong.push("256 colours");
    }
    terminal.type_keys(b"q");
    let colorterm = colorterm_of_a_program(&terminal);
    if colorterm != "truecolor" {
        wrong.push("a program not told of its terminal's truecolor");
    }
    assert!(
        wrong.is_empty(),
        "{wrong:?}; the terminal was sent {text:?}"
    );
}

/// A terminal that attaches after another is drawn on as itself, not as the
/// one before it.
#[test]
fn a_second_terminal_isnt_drawn_on_as_the_first_that_attached() {
    let dirs = Dirs::new();
    let _jar = session_from(&dirs, &[]);
    let mut first = attach_from(
        &dirs,
        &[
            ("TMUX", "/tmp/tmux-0/default,1,0"),
            ("COLORTERM", "truecolor"),
        ],
    );
    first.wait_for("a title for tmux", "\x1bPtmux;\x1b\x1b]2;");
    first.type_keys(b"\x04\x04");
    first.exit();
    let second = attach_from(&dirs, &[]);
    second.wait_for("a bare title", "\x1b]2;");
    let text = since_set_up(&second);
    assert!(!text.contains(TMUX_WRAP), "{text:?}");
    assert!(!draws_24bit(&text), "{text:?}");
}

/// A truecolor terminal inside tmux.
const IN_TMUX: &[(&str, &str)] = &[
    ("TERM", "tmux-256color"),
    ("TERM_PROGRAM", "tmux"),
    ("TMUX", "/tmp/tmux-0/default,1,0"),
    ("COLORTERM", "truecolor"),
];

/// A copy and a notification reach the terminal outside the tmux attached
/// from, though the session started outside one, and a signal that ends
/// `spyc attach` puts that terminal's title back.
#[test]
fn a_copy_a_notification_and_the_way_out_go_through_the_attached_tmux() {
    let dirs = Dirs::new();
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        "[clipboard]\nvia = \"osc52\"\n",
    )
    .unwrap();
    let _jar = session_from(&dirs, &[]);
    let mut terminal = attach_from(&dirs, IN_TMUX);
    terminal.type_keys(b"yf");
    terminal.wait_for("the copy", "]52;");
    let wrapped = |osc: &str| format!("\x1bPtmux;\x1b\x1b{osc}");
    assert!(terminal.text().contains(&wrapped("]52;")), "the copy");
    // On macOS it would show a real notification too.
    if cfg!(not(target_os = "macos")) {
        terminal.type_keys(b":notify test\r");
        terminal.wait_for("the notification", "]9;");
        let text = terminal.text();
        assert!(text.contains(&wrapped("]9;")), "the notification");
    }
    send_signal(
        terminal.child.process_id().unwrap(),
        rustix::process::Signal::TERM,
    );
    terminal.exit();
    let text = terminal.text();
    assert!(text.contains(&wrapped("[23;0t")), "the way out: {text:?}");
}

/// `--color` holds for each terminal that attaches, whatever it claims.
#[test]
fn a_session_told_its_colours_keeps_them_on_a_terminal_that_claims_more() {
    let dirs = Dirs::new();
    let _jar = session_given(&dirs, &[], &["--color", "256"]);
    let terminal = attach_from(&dirs, &[("COLORTERM", "truecolor")]);
    let text = since_set_up(&terminal);
    assert!(!draws_24bit(&text), "{text:?}");
}

/// A terminal that names no `COLORTERM` and says it keeps a 24-bit colour,
/// as one attached over SSH.
const KEEPS_24BIT: &[(&[u8], &[u8])] = &[
    (b"\x1b[?u", b"\x1b[?0u"),
    (b"\x1b[16t", b"\x1b[6;16;8t"),
    (b"\x1bP$qm\x1b\\", b"\x1bP1$r0;38:2::1:2:3m\x1b\\"),
    (b"\x1b[c", b"\x1b[?62;22c"),
    (b"\x1b[5n", b"\x1b[0n"),
    (b"\x1b[6n", b"\x1b[1;1R"),
];

/// A program that takes a terminal known for truecolor by its answer alone is
/// told so.
#[test]
fn a_program_is_told_of_the_truecolor_its_terminal_answered() {
    let dirs = Dirs::new();
    let _jar = session_from(&dirs, &[]);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let terminal = Attached::start_answering(&dirs, spyc, &["attach"], &[], KEEPS_24BIT);
    terminal.wait_drawn(PICTURE);
    let text = since_set_up(&terminal);
    assert!(draws_24bit(&text), "premise: {text:?}");
    assert_eq!(colorterm_of_a_program(&terminal), "truecolor");
}

/// `:upgrade` in a session attached to from tmux goes on drawing in tmux.
#[test]
fn an_upgrade_in_place_still_draws_on_the_terminal_attached() {
    let dirs = Dirs::new();
    let _sessions = EndSessions(&dirs);
    let built = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let bin = dirs.root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let spyc = bin.join("spyc");
    fork_lock::copy_program(built, &spyc).unwrap();
    fork_lock::copy_program(built.with_file_name("spyc-jar"), bin.join("spyc-jar")).unwrap();
    let mut plain = Attached::start_program(&dirs, &spyc, &[], &[]);
    plain.wait_drawn(&dirs.mark());
    plain.type_keys(b"\x04\x04");
    plain.exit();

    let vars: Vec<(&str, &Path)> = IN_TMUX.iter().map(|(k, v)| (*k, Path::new(*v))).collect();
    let mut terminal = Attached::start_program(&dirs, &spyc, &["attach"], &vars);
    terminal.wait_drawn(&dirs.mark());
    let set_up = || terminal.text().matches(ALT_SCREEN).count();
    let before = set_up();
    fork_lock::copy_program(built, bin.join("new")).unwrap();
    std::fs::rename(bin.join("new"), &spyc).unwrap();
    terminal.type_keys(b":upgrade\r");
    eventually("the new spyc to set the terminal up", || set_up() > before);
    terminal.wait_drawn(&dirs.mark());
    eventually("a title", || since_set_up(&terminal).contains("]2;"));
    let text = since_set_up(&terminal);
    assert!(text.contains("\x1bPtmux;\x1b\x1b]2;"), "{text:?}");
    assert!(draws_24bit(&text), "{text:?}");

    terminal.type_keys(b"\x1c");
    assert!(terminal.exit().success(), "{:?}", terminal.text());
    has_its_own(&terminal, "a detach in tmux after an upgrade");
}
