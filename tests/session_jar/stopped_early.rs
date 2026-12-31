//! #2212: a terminal that attaches and doesn't read, as after `^s` or over an
//! SSH connection whose client is asleep. The session's spyc puts off its look
//! at it and answers its agents; once the terminal reads, spyc finds out what
//! it has (its images, its keyboard), and takes what was typed there in order.

use super::stalled::Mcp;
use super::typed_early::{LOOKS, PARKS, taken_until};
use super::*;

const PICTURE: &str = "picture.png";

/// The terminal's writer about to write what it holds.
pub const WRITES: &str = "terminal.writes";

/// spyc in a session's own jar, a picture under its cursor and its keys traced.
/// It stops at [`LOOKS`], [`PARKS`] and [`WRITES`] once the test has made their FIFOs in
/// the directory given back.
pub fn session_with_a_picture(dirs: &Dirs) -> (Jar, PathBuf) {
    image::RgbImage::from_pixel(16, 16, image::Rgb([200, 30, 30]))
        .save(dirs.project.join(PICTURE))
        .unwrap();
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    let points = [LOOKS, PARKS, WRITES].join(",");
    let env = [
        ("SPYC_KEY_TRACE", Path::new("1")),
        ("SPYC_PAUSE", Path::new(&points)),
        ("SPYC_PAUSE_DIR", &pause),
    ];
    keep_token(dirs, NAME);
    let jar = Jar::start_spyc(dirs, session_socket(dirs, NAME), &[], &env, &[]);
    jar.wait_for_spyc();
    eventually("spyc to have its picture under the cursor", || {
        dirs.context_shows(PICTURE)
    });
    (jar, pause)
}

/// `spyc attach ARGS` in a terminal that reads only while nothing holds
/// `gate`, once the session's jar has taken it.
pub fn attach(dirs: &Dirs, jar: &Jar, args: &[&str], gate: &Arc<Mutex<()>>) -> Attached {
    attach_at(dirs, jar, args, (Arc::clone(gate), None))
}

/// [`attach`], reading as [`Attached::start_gated`] has it.
pub fn attach_at(
    dirs: &Dirs,
    jar: &Jar,
    args: &[&str],
    reads: (Arc<Mutex<()>>, Option<u32>),
) -> Attached {
    let attach = (Path::new(env!("CARGO_BIN_EXE_spyc")), args);
    let terminal = Attached::start_gated(dirs, attach, &[], KITTY, (30, 100), reads);
    let client = terminal.child.process_id().map(|p| p.to_string());
    eventually("the session's jar to have the terminal", || {
        jar.described("owner").as_deref() == Some("connected")
            && jar.described("owner_pid") == client
    });
    terminal
}

/// spyc's loop answers an agent's calls: more of them than it could before it
/// had come to the terminal.
pub fn answers_an_agent(mcp: &mut Mcp) {
    for call in 0..20 {
        // Its loop alone answers this one.
        let asked = serde_json::json!({ "name": "list_scopes", "arguments": {} });
        let reply = mcp.request("tools/call", asked);
        assert!(
            reply.get("error").is_none() && reply["result"]["isError"] != true,
            "call {call}, with a terminal attached that doesn't read: {reply}"
        );
        std::thread::sleep(READ_POLL / 4);
    }
}

/// Once `terminal` reads, spyc has pushed its keyboard flag and draws the
/// picture in its own protocol, and the keys spyc took are `typed`, then `G`.
pub fn is_known(dirs: &Dirs, terminal: &Attached, typed: &[&str]) {
    let since = || {
        let text = terminal.text();
        let at = text.rfind(ALT_SCREEN).unwrap_or(text.len());
        text[at..].to_string()
    };
    terminal.wait_drawn(PICTURE);
    for (what, sent) in [
        ("the keyboard flag", KITTY_PUSH),
        ("the picture", "a=T,U=1"),
    ] {
        patience::until_seen(
            what,
            Duration::from_millis(50),
            || since().contains(sent),
            || format!("the terminal was sent:\n{:?}", since()),
        );
    }
    terminal.type_keys(b"G");
    let mut wanted: Vec<String> = typed.iter().map(|k| (*k).to_string()).collect();
    wanted.push("Char('G')".to_string());
    assert_eq!(taken_until(dirs, "Char('G')"), wanted, "the keys spyc took");
}

/// Everything spyc sends a terminal as it sets it up fits in what lies between
/// them, so spyc's question is written, and no answer comes in time.
#[test]
fn a_terminal_that_attaches_and_doesnt_read_is_looked_at_once_it_does() {
    let dirs = Dirs::new();
    let (jar, _) = session_with_a_picture(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let gate = Arc::new(Mutex::new(()));
    let stopped = gate.lock().unwrap();
    let terminal = attach(&dirs, &jar, &["attach", NAME], &gate);
    answers_an_agent(&mut mcp);
    terminal.type_keys(b"jk\r");
    answers_an_agent(&mut mcp);
    drop(stopped);
    is_known(&dirs, &terminal, &["Char('j')", "Char('k')", "Enter"]);
}

/// What spyc wrote before the terminal took the session over still waits, so
/// it is asked nothing yet.
#[test]
fn a_terminal_that_takes_over_with_a_frame_waiting_is_set_up_once_that_is_taken() {
    let dirs = Dirs::new();
    let (jar, pause) = session_with_a_picture(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let first = Attached::start(&dirs, &["attach", NAME]);
    first.wait_drawn(PICTURE);
    own_jar::fifo(&pause, WRITES);
    first.type_keys(b"\r");
    let writes = held_at(pause.join(WRITES));
    let gate = Arc::new(Mutex::new(()));
    let stopped = gate.lock().unwrap();
    let second = attach(&dirs, &jar, &["attach", "-d", NAME], &gate);
    answers_an_agent(&mut mcp);
    second.type_keys(b"jk");
    answers_an_agent(&mut mcp);
    drop(writes);
    answers_an_agent(&mut mcp);
    drop(stopped);
    is_known(&dirs, &second, &["Enter", "Char('j')", "Char('k')"]);
}

/// A question the terminal before showed, still up while the look at this one
/// is put off: a key typed there by then answers nothing.
#[test]
fn a_key_typed_while_the_look_is_put_off_answers_no_question_unseen() {
    use super::unseen_question::{ASKS, STOPPED, let_go, session_with_a_script};
    let dirs = Dirs::new();
    let pause = dirs.root.path().join("pause");
    std::fs::create_dir(&pause).unwrap();
    let (jar, first) = session_with_a_script(
        &dirs,
        &[
            ("SPYC_PAUSE", Path::new(WRITES)),
            ("SPYC_PAUSE_DIR", &pause),
        ],
    );
    let mut mcp = Mcp::connect(&dirs, &jar);
    first.wait_for("the question", ASKS);
    own_jar::fifo(&pause, WRITES);
    send_signal(spyc_of(&jar), rustix::process::Signal::WINCH);
    let writes = held_at(pause.join(WRITES));
    first.close();
    eventually("the first terminal to have let go", || let_go(&jar));
    let second = Terminal::attach(&jar, (30, 100), KITTY);
    answers_an_agent(&mut mcp);
    second.type_keys(b"j");
    eventually("spyc to take the key in", || {
        let keys = late_reply::traced_keys(&dirs);
        keys.iter().any(|k| k.contains("Char('j')"))
    });
    answers_an_agent(&mut mcp);
    drop(writes);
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

/// The terminal stops as spyc begins to set it up: the question itself waits
/// in the writer until the wait for an answer is over.
#[test]
fn a_terminal_that_stops_as_it_is_set_up_is_asked_again() {
    let dirs = Dirs::new();
    let (jar, pause) = session_with_a_picture(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    own_jar::fifo(&pause, PARKS);
    let terminal = attach(&dirs, &jar, &["attach", NAME], &Arc::default());
    let parks = held_at(pause.join(PARKS));
    own_jar::fifo(&pause, WRITES);
    drop(parks);
    let writes = held_at(pause.join(WRITES));
    answers_an_agent(&mut mcp);
    terminal.type_keys(b"jk\r");
    answers_an_agent(&mut mcp);
    drop(writes);
    is_known(&dirs, &terminal, &["Char('j')", "Char('k')", "Enter"]);
}
