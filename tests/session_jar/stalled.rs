//! #2188 and #2189: a terminal that stops reading, as an SSH client stopped
//! or a computer asleep stops, while a tab in view prints steadily. The
//! session's spyc goes on answering its agents, and another terminal takes
//! the session over.

use std::io::{BufRead, Read};
use std::os::unix::net::UnixStream;

use super::*;

/// What the flooding tab prints, which its command line doesn't spell.
const FLOOD: &str = "SPYC_FLOOD";

/// A file only the last listing holds, its name short enough that no column
/// cuts it.
const LAST: &str = "zz-last";

/// How many listings an agent has spyc show while its terminal isn't
/// reading: far more frames than every buffer between spyc and the terminal
/// holds, the jar's window included.
const ROUNDS: usize = 1500;

/// The session's jar, a small window ahead of its terminal, so a terminal
/// that stops reading holds it back soon; its pane shows a tab printing
/// steadily, a hundred lines every few milliseconds; and a terminal attached
/// to it, drawn, the flood in view.
fn flooding(dirs: &Dirs) -> (Jar, Attached) {
    let jar = Jar::start_with(dirs, session_socket(dirs, NAME), &["--window", "65536"]);
    keep_token(dirs, NAME);
    jar.wait_for_spyc();
    let term = Attached::start(dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    // A session's spyc restores its own tabs, so `[pane] tabs` opens none:
    // the tab is opened as a user opens one.
    term.type_keys(b"\x01c");
    term.wait_for("the new tab's prompt", "pane command:");
    // The prompt offers `claude`: rubbed out first.
    term.type_keys(b"\x7f\x7f\x7f\x7f\x7f\x7f");
    let flood = test_programs::sh_c(&test_programs::floods_marked_lines());
    term.type_keys(format!("{flood}\r").as_bytes());
    term.wait_for("the tab's flood in view", FLOOD);
    (jar, term)
}

/// Two directories of long-named files, every cell of each listing apart
/// from the other's, and a third holding [`LAST`].
fn listings(dirs: &Dirs) -> ([PathBuf; 2], PathBuf) {
    let two = [("one", 'o'), ("two", 'w')].map(|(side, fill)| {
        let dir = dirs.project.join(side);
        std::fs::create_dir(&dir).unwrap();
        let fill = fill.to_string().repeat(60);
        for i in 0..40 {
            std::fs::write(dir.join(format!("{i:02}{fill}")), "").unwrap();
        }
        dir
    });
    let last = dirs.project.join("last");
    std::fs::create_dir(&last).unwrap();
    std::fs::write(last.join(LAST), "").unwrap();
    (two, last)
}

/// A connection to the session's spyc's MCP socket, as an agent's makes.
struct Mcp {
    stream: std::io::BufReader<UnixStream>,
    next: u64,
}

impl Mcp {
    fn connect(dirs: &Dirs, jar: &Jar) -> Self {
        let sock = dirs.state.join(format!("spyc/mcp-{}.sock", spyc_of(jar)));
        let mut stream = None;
        eventually("spyc's MCP socket accepts", || {
            stream = UnixStream::connect(&sock).ok();
            stream.is_some()
        });
        let stream = stream.unwrap();
        stream.set_read_timeout(Some(patience::HANG_GUARD)).unwrap();
        spyc_jar::patience::install_hang_sampler();
        let mut mcp = Self {
            stream: std::io::BufReader::new(stream),
            next: 0,
        };
        let init = mcp.request("initialize", serde_json::json!({}));
        assert!(init.get("result").is_some(), "initialize: {init}");
        mcp
    }

    /// Send `method` with `params`, and read frames until its reply.
    fn request(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.next += 1;
        let id = self.next;
        let body =
            serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
                .to_string();
        write!(
            self.stream.get_mut(),
            "Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        loop {
            let reply = self.frame();
            if reply["id"] == id {
                return reply;
            }
        }
    }

    /// The next frame spyc sends, read under the hang guard, which is no
    /// verdict.
    fn frame(&mut self) -> serde_json::Value {
        let mut len = 0;
        loop {
            let mut line = String::new();
            if let Err(e) = self.stream.read_line(&mut line) {
                hang_guard(&e);
            }
            let line = line.trim();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.strip_prefix("Content-Length:") {
                len = n.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; len];
        if let Err(e) = self.stream.read_exact(&mut body) {
            hang_guard(&e);
        }
        serde_json::from_slice(&body).unwrap()
    }

    /// Have spyc show `dir`; why not, when it didn't.
    fn navigate(&mut self, dir: &Path) -> Result<(), String> {
        let reply = self.request(
            "tools/call",
            serde_json::json!({ "name": "navigate_to", "arguments": { "path": dir } }),
        );
        if reply.get("error").is_some() || reply["result"]["isError"] == true {
            return Err(reply.to_string());
        }
        Ok(())
    }

    /// [`ROUNDS`] listings, one after the other, each answered by spyc's loop
    /// before the next is asked.
    fn navigate_rounds(&mut self, two: &[PathBuf; 2]) {
        for round in 0..ROUNDS {
            if let Err(why) = self.navigate(&two[round % 2]) {
                panic!(
                    "spyc didn't answer call {round} of {ROUNDS} with its terminal not reading: {why}"
                );
            }
        }
    }

    /// Have spyc draw [`ROUNDS`] listings, far more than every buffer between
    /// it and a terminal that isn't reading holds, so that the terminal's
    /// client waits in a write: or fewer, once one isn't answered, since a
    /// loop that stopped has met a buffer already full.
    fn fill(&mut self, two: &[PathBuf; 2]) {
        for round in 0..ROUNDS {
            if self.navigate(&two[round % 2]).is_err() {
                return;
            }
        }
    }
}

/// A read of spyc's reply that the hang guard ended: no verdict.
fn hang_guard(e: &std::io::Error) -> ! {
    spyc_jar::patience::install_hang_sampler();
    panic!(
        "hang guard, not a verdict: spyc's reply, read under it ({:?}): {e}",
        patience::HANG_GUARD
    )
}

/// Wait for `term` to show the session drawn, or fail on what the takeover
/// said instead.
fn taken_over(term: &Attached) {
    let mut patience = patience::Patience::new("the session drawn on the terminal that took it");
    loop {
        let text = term.text();
        assert!(
            !text.contains("didn't let go"),
            "the takeover failed: {text:?}"
        );
        if text
            .rfind(ALT_SCREEN)
            .is_some_and(|at| text[at..].contains(NAME))
        {
            return;
        }
        patience.tick(|| format!("the terminal showed:\n{text:?}\n{}", term.screen_and_log()));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// #2188: with its terminal not reading and a tab printing in view, the
/// session's spyc answers every call an agent makes, and once the terminal
/// reads again it draws the screen as it is then.
#[test]
fn a_terminal_that_stops_reading_leaves_the_sessions_spyc_answering() {
    let dirs = Dirs::new();
    let (two, last) = listings(&dirs);
    let (jar, term) = flooding(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let stalled = term.stop_reading();
    mcp.navigate_rounds(&two);
    mcp.navigate(&last)
        .unwrap_or_else(|why| panic!("the last call, the terminal not reading: {why}"));
    drop(stalled);
    term.wait_for("the last listing, drawn once the terminal reads", LAST);
}

/// #2189: a terminal whose client waits in a write to it, its terminal not
/// reading, is taken over from another: the client ends on the takeover's
/// SIGTERM mid-write, and the session is drawn on the other.
#[test]
fn a_session_whose_terminal_stopped_reading_is_taken_over() {
    let dirs = Dirs::new();
    let (two, _) = listings(&dirs);
    let (jar, mut first) = flooding(&dirs);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let stalled = first.stop_reading();
    // Every buffer to the first terminal full, so its client waits in a
    // write when the SIGTERM comes.
    mcp.fill(&two);
    let second = Attached::start(&dirs, &["attach", NAME]);
    second.wait_for("the takeover said", "taking it over");
    taken_over(&second);
    drop(stalled);
    let ended = first.exit();
    assert_eq!(
        ended.exit_code(),
        128 + 15,
        "the first client didn't end on its SIGTERM: {ended:?}"
    );
}

/// #2189: a client that doesn't end on the takeover's SIGTERM is ended
/// anyway, and the session drawn on the terminal that took it: here a
/// `spyc-jar attach` that ignores SIGTERM.
#[test]
fn a_client_that_ignores_the_takeovers_sigterm_is_ended_and_the_session_taken() {
    let dirs = Dirs::new();
    let jar = session(&dirs, NAME);
    let binary = Path::new(env!("CARGO_BIN_EXE_spyc")).with_file_name("spyc-jar");
    let script = format!(
        "trap '' TERM; exec '{}' attach '{}' '{}'",
        binary.display(),
        jar.socket.display(),
        token_file(&dirs, NAME).display()
    );
    let mut deaf = Attached::start_program(&dirs, Path::new("/bin/sh"), &["-c", &script], &[]);
    deaf.wait_drawn(NAME);
    let pid = deaf.child.process_id().unwrap().to_string();
    eventually("the session's client is the one ignoring SIGTERM", || {
        jar.described("owner_pid").as_deref() == Some(pid.as_str())
    });
    let mut second = Attached::start(&dirs, &["attach", NAME]);
    second.wait_for("the takeover said", "taking it over");
    taken_over(&second);
    let ended = deaf.exit();
    assert!(
        !ended.success(),
        "the client ignoring SIGTERM went on: {ended:?}"
    );
    second.quit_spyc();
}

/// How long spyc's CPU time is watched while it has nothing to do.
#[cfg(target_os = "linux")]
const WATCHED: Duration = Duration::from_secs(4);

/// The most CPU an idle spyc uses over [`WATCHED`], in clock ticks (a
/// hundredth of a second each): a tenth of it. A loop going round without a
/// wait uses nearly all of it, or under load whatever share it is given.
#[cfg(target_os = "linux")]
const IDLE_TICKS: u64 = 40;

/// #2188: with its terminal not reading, a full repaint asked for meanwhile
/// (an agent's `open_worktree` opens column b, which asks one) leaves the
/// session's spyc idle: its loop waits for the terminal and never goes round
/// without a wait. The owed frame, the repaint with it, is drawn once the
/// terminal reads.
#[cfg(target_os = "linux")]
#[test]
fn a_repaint_asked_while_the_terminal_stalls_leaves_spyc_idle() {
    let dirs = Dirs::new();
    let (two, last) = listings(&dirs);
    let jar = Jar::start_with(&dirs, session_socket(&dirs, NAME), &["--window", "65536"]);
    keep_token(&dirs, NAME);
    jar.wait_for_spyc();
    let term = Attached::start(&dirs, &["attach", NAME]);
    term.wait_drawn(NAME);
    let mut mcp = Mcp::connect(&dirs, &jar);
    let stalled = term.stop_reading();
    mcp.navigate_rounds(&two);
    let reply = mcp.request(
        "tools/call",
        serde_json::json!({ "name": "open_worktree", "arguments": { "path": last } }),
    );
    assert!(
        reply.get("error").is_none() && reply["result"]["isError"] != true,
        "open_worktree, the terminal not reading: {reply}"
    );
    let spyc = spyc_of(&jar);
    // utime and stime, in clock ticks: fields 14 and 15 of /proc/PID/stat,
    // counted after the command's closing parenthesis.
    let cpu = || -> u64 {
        let stat = std::fs::read_to_string(format!("/proc/{spyc}/stat")).unwrap();
        let rest = &stat[stat.rfind(')').unwrap() + 2..];
        let fields: Vec<&str> = rest.split_whitespace().collect();
        fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
    };
    std::thread::sleep(Duration::from_secs(1));
    let before = cpu();
    std::thread::sleep(WATCHED);
    let ticks = cpu() - before;
    eprintln!("spyc used {ticks} ticks of CPU over {WATCHED:?}, its terminal not reading");
    drop(stalled);
    term.wait_for("column b's listing, drawn once the terminal reads", LAST);
    assert!(
        ticks < IDLE_TICKS,
        "spyc used {ticks} ticks of CPU over {WATCHED:?} with its terminal not reading and nothing to do"
    );
}
