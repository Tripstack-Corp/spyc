//! #1864, #2234: a session started in one terminal and attached to from
//! another is drawn on that one as what it is, by a real `spyc attach`
//! there: its tmux or none, its image protocol, its colours.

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
    image::RgbImage::from_pixel(16, 16, image::Rgb([200, 30, 30]))
        .save(dirs.project.join(PICTURE))
        .unwrap();
    let vars: Vec<(&str, &Path)> = vars.iter().map(|(k, v)| (*k, Path::new(*v))).collect();
    keep_token(dirs, NAME);
    let jar = Jar::start_env(dirs, session_socket(dirs, NAME), &vars);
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
    first.type_keys(b"\x04");
    first.exit();
    let second = attach_from(&dirs, &[]);
    second.wait_for("a bare title", "\x1b]2;");
    let text = since_set_up(&second);
    assert!(!text.contains(TMUX_WRAP), "{text:?}");
    assert!(!draws_24bit(&text), "{text:?}");
}
