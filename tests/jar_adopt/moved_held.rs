//! #2107: a move with the tab's jar held as the spyc the tab left lets it go
//! (`SPYC_JAR_PAUSE=owner-leaving`), so the jar still names that spyc when
//! the agent's proxy follows it. The agent's first call after the move is
//! answered by the spyc the tab moved to, never run in the spyc it left, and
//! so is the call after it. A proxy the agent starts then, whose own
//! `initialize` no spyc has answered, has it answered by the spyc the tab
//! moved to. So is a call made while the spyc the tab leaves is still
//! starting the moved session's jar (#2037), held at a pause point
//! (`SPYC_PAUSE`); when that jar doesn't start, the call is answered by the
//! spyc the tab stays in.
//!
//! #2133, #2145: the spyc the tab moved to waits for the held jar, however
//! long it is held, and takes it back once it is let on; it never leaves the
//! tab detached as another spyc's.

use super::*;
use crate::fork_lock::Fork;

/// What the spyc a tab left logs when it refuses the proxy's replay
/// (`src/mcp/server.rs`, `src/mcp/protocol.rs`).
const REFUSED: &str = "refused an initialize for a pane that moved";

/// What a proxy logs when a spyc it followed to answers the `initialize` it
/// was sent "not run" (`src/mcp/follow.rs`).
const PASSED_BY: &str = "the spyc it followed to says the pane has left it";

const INITIALIZE: &str = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}";
const INITIALIZED: &str = "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}";

/// How the tab leaves the spyc it starts in.
#[derive(Clone, Copy, Debug)]
enum Move {
    Tab,
    Project,
}

/// [`dirs_running`], its one tab hosting `agent`.
fn dirs_hosting(rest: &str, agent: &str) -> Dirs {
    let d = dirs_running(rest);
    std::fs::write(
        d.home.join(".spycrc.toml"),
        format!(
            "[[pane.tab]]\ncommand = \"sh -c 'echo $$ > {}; {rest}'\"\nagent = \"{agent}\"\n",
            d.pidfile.display()
        ),
    )
    .unwrap();
    d
}

/// The session sockets under `dirs` whose jars answer.
fn live_sessions(dirs: &Dirs) -> Vec<PathBuf> {
    std::fs::read_dir(dirs.runtime.join("spyc/sessions"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sock") && described(p, "pid").is_some())
        .collect()
}

/// The answer to `get_spyc_context` as call `id`, read: the pid of the spyc
/// that answered and the pane it names, or the error.
fn context_in(reply: Option<&serde_json::Value>) -> String {
    let Some(reply) = reply else {
        return "the proxy ended".to_string();
    };
    let text = reply["result"]["content"][0]["text"].as_str().unwrap_or("");
    let ctx: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    match ctx["pid"].as_i64() {
        Some(pid) => format!(
            "pid {pid}, pane {}",
            ctx.get("pane")
                .map_or_else(|| "none".to_string(), ToString::to_string)
        ),
        None => format!("error {reply}"),
    }
}

/// Open a second project, so the first can leave by `:detach project`; its
/// startup tab, this spyc's, is left for `left` to end.
fn open_a_second_project(first: &Spyc, dirs: &Dirs, tab_socket: &Path, left: &mut Leftovers) {
    let elsewhere = dirs.root.path().join("elsewhere-proj");
    std::fs::create_dir(&elsewhere).unwrap();
    first.type_keys(b" n");
    first.eventually("the open-project prompt", || first.shows("open project:"));
    // The prompt starts at the directory in view: cleared first.
    first.type_keys(format!("\x15{}\r", elsewhere.display()).as_bytes());
    let jars = dirs.runtime.join("spyc").join("jars");
    let this_spyc = first.pid().to_string();
    let mut second = None;
    first.eventually("the second project's tab is this spyc's", || {
        second = sockets_under(&jars)
            .into_iter()
            .filter(|s| s != tab_socket)
            .find(|s| described(s, "owner_pid").as_deref() == Some(this_spyc.as_str()));
        second.is_some()
    });
    let second = second.unwrap();
    for key in ["pid", "program_pid"] {
        if let Some(pid) = described(&second, key).and_then(|p| p.parse().ok()) {
            left.0.push(pid);
        }
    }
}

/// A spyc whose one tab hosts an agent in a jar that holds at
/// `owner-leaving`, and the environment the agent was given. Its fields drop
/// in order: the spyc first, its directories last.
struct Held {
    first: Spyc,
    left: Leftovers,
    tab_socket: PathBuf,
    agent_env: Vec<(String, String)>,
    pause: PathBuf,
    dirs: Dirs,
    _probe: tempfile::NamedTempFile,
}

/// [`a_tab_hosting`], its jar held at `owner-leaving` once [`hold`] says.
fn a_tab_whose_jar_holds(agent: &str) -> Held {
    a_tab_hosting(agent, true)
}

/// A spyc whose one tab hosts `agent` in a jar, which can be held as the
/// spyc lets it go when `pausable`, and the environment the agent was given.
fn a_tab_hosting(agent: &str, pausable: bool) -> Held {
    a_tab_hosting_with(agent, pausable, None, &[])
}

/// [`a_tab_hosting`], its spyc started with `more` in its environment.
fn a_tab_hosting_env(agent: &str, pausable: bool, more: &[(&str, &std::ffi::OsStr)]) -> Held {
    a_tab_hosting_with(agent, pausable, None, more)
}

/// [`a_tab_hosting`], its spyc also asked to stop at its pause point `point`
/// (`SPYC_PAUSE`) once [`spyc_held_at`] makes that FIFO.
fn a_tab_hosting_paused_at(agent: &str, pausable: bool, point: Option<&'static str>) -> Held {
    a_tab_hosting_with(agent, pausable, point, &[])
}

/// [`a_tab_hosting`], its spyc asked to stop at `point` as
/// [`a_tab_hosting_paused_at`]'s is, and started with `more` in its
/// environment as [`a_tab_hosting_env`]'s is.
fn a_tab_hosting_with(
    agent: &str,
    pausable: bool,
    point: Option<&'static str>,
    more: &[(&str, &std::ffi::OsStr)],
) -> Held {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    a_tab_hosting_from(spyc, agent, pausable, point, more)
}

/// [`a_tab_hosting_with`], its spyc the one at `spyc`.
fn a_tab_hosting_from(
    spyc: &Path,
    agent: &str,
    pausable: bool,
    point: Option<&'static str>,
    more: &[(&str, &std::ffi::OsStr)],
) -> Held {
    let probe = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    let env_file = probe.path().to_path_buf();
    let dirs = dirs_hosting(
        &format!("env > {}; printf ready-mark; exec cat", env_file.display()),
        agent,
    );
    let pause = dirs.root.path().join("jp");
    std::fs::create_dir(&pause).unwrap();
    let mut left = Leftovers(Vec::new());
    let pausing = [
        ("SPYC_JAR_PAUSE", std::ffi::OsStr::new("owner-leaving")),
        ("SPYC_JAR_PAUSE_DIR", pause.as_os_str()),
    ];
    let mut extra: Vec<(&str, &std::ffi::OsStr)> = Vec::new();
    if pausable {
        extra.extend(pausing);
    }
    if let Some(point) = point {
        extra.push(("SPYC_PAUSE", std::ffi::OsStr::new(point)));
        extra.push(("SPYC_PAUSE_DIR", pause.as_os_str()));
    }
    extra.extend_from_slice(more);
    let first = Spyc::start_from_env(spyc, &dirs, &[], &extra);
    left.0.push(first.pid());
    first.eventually("the tab's program starts", || {
        !noted(&dirs.pidfile).is_empty()
    });
    first.eventually("the tab's output shows", || first.shows("ready-mark"));
    // spyc asks once whether to wire the agent up; no.
    first.eventually("the agent-wiring question", || {
        squeezed(&first.since_last_screen()).contains("[y]yes[n]no")
    });
    first.type_keys(b"n");
    left.0.push(noted(&dirs.pidfile)[0]);
    let mut tab_socket = None;
    eventually("the session records the tab's jar", || {
        tab_socket = saved_jar_socket(&dirs.state);
        tab_socket.is_some()
    });
    let tab_socket = tab_socket.unwrap();
    if let Some(jar) = described(&tab_socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }
    let agent_env: Vec<(String, String)> = std::fs::read_to_string(&env_file)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| matches!(*k, "SPYC_MCP_SOCK" | "SPYC_PANE_ID" | "SPYC_JAR_SOCKET"))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    assert_eq!(agent_env.len(), 3, "{agent_env:?}");
    Held {
        first,
        left,
        tab_socket,
        agent_env,
        pause,
        dirs,
        _probe: probe,
    }
}

/// The tab's jar, held as its spyc lets it go, until [`Holding::let_on`].
struct Holding {
    go: mpsc::Sender<()>,
    releaser: std::thread::JoinHandle<()>,
}

impl Holding {
    fn let_on(self) {
        let _ = self.go.send(());
        self.releaser.join().unwrap();
    }
}

fn hold(pause: &Path) -> Holding {
    let fifo = pause.join("owner-leaving");
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo");
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let releaser = std::thread::spawn(move || {
        // A hang guard: the test lets the jar on long before.
        let _ = go_rx.recv_timeout(Duration::from_secs(60));
        let mut go = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&fifo)
            .unwrap();
        go.write_all(&[0; 8]).unwrap();
        std::fs::remove_file(&fifo).unwrap();
    });
    Holding {
        go: go_tx,
        releaser,
    }
}

/// Move the tab `how`: the name of the session it moves to, and the pid of
/// that session's spyc.
fn move_away(held: &mut Held, how: Move) -> (String, i64) {
    let before = live_sessions(&held.dirs);
    type_the_move(held, how);
    let mut session = None;
    held.first.eventually("a new session jar", || {
        session = live_sessions(&held.dirs)
            .into_iter()
            .find(|p| !before.contains(p));
        session.is_some()
    });
    let session = session.unwrap();
    let name = session.file_stem().unwrap().to_string_lossy().into_owned();
    if let Some(jar) = described(&session, "pid").and_then(|p| p.parse().ok()) {
        held.left.0.push(jar);
    }
    let mut moved = None;
    held.first.eventually("the session's spyc runs", || {
        moved = described(&session, "program_pid").filter(|p| p != "0");
        moved.is_some()
    });
    let moved: i32 = moved.unwrap().parse().unwrap();
    held.left.0.push(moved);
    (name, i64::from(moved))
}

/// Move the tab `how`, without a wait: `:detach tab 1` or `:detach project`.
fn type_the_move(held: &Held, how: Move) {
    match how {
        Move::Tab => held.first.type_keys(b":detach tab 1\r"),
        Move::Project => {
            let project = held
                .dirs
                .project
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            held.first
                .type_keys(format!(":detach project {project}\r").as_bytes());
        }
    }
}

/// The premise of a held move: the tab's jar still names the spyc it left.
fn still_held(held: &Held) {
    assert_eq!(
        described(&held.tab_socket, "owner_pid"),
        Some(held.first.pid().to_string()),
        "premise: the held jar still names the spyc the tab left"
    );
}

/// Wait until the log shows `what`, or a reply comes first: that reply, and
/// whether the log showed `what`.
fn reply_or_logged(held: &Held, proxy: &Proxy, what: &str) -> (Option<String>, bool) {
    let log = held.dirs.state.join("spyc").join("mcp.log");
    let logged = || std::fs::read_to_string(&log).is_ok_and(|l| l.contains(what));
    let mut early = None;
    held.first
        .eventually(&format!("{what:?} logged, or a reply"), || {
            if let Ok(line) = proxy.replies.try_recv() {
                early = Some(line);
            }
            early.is_some() || logged()
        });
    let seen = logged();
    (early, seen)
}

/// Let the held jar on, then the reply: `early`, or the next to come.
fn let_on_then_reply(
    holding: Holding,
    proxy: &mut Proxy,
    early: Option<String>,
) -> Option<serde_json::Value> {
    holding.let_on();
    reply_after(proxy, early)
}

/// The reply: `early`, or the next to come.
fn reply_after(proxy: &mut Proxy, early: Option<String>) -> Option<serde_json::Value> {
    match early {
        Some(line) => Some(serde_json::from_str(&line).unwrap()),
        None => proxy.reply(),
    }
}

/// Wait until the spyc `owner` owns the tab's jar.
fn taken_back(held: &Held, owner: i64) {
    held.first
        .eventually(&format!("spyc {owner} owns the tab's jar"), || {
            described(&held.tab_socket, "owner_pid") == Some(owner.to_string())
        });
}

/// The answer to `get_spyc_context` as request `id`, as [`context_in`]
/// reads it.
fn context(proxy: &mut Proxy, id: u32) -> String {
    proxy.send(&context_call(id));
    context_in(proxy.reply().as_ref())
}

/// `get_spyc_context` as request `id`.
fn context_call(id: u32) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":\"get_spyc_context\",\"arguments\":{{}}}}}}"
    )
}

fn first_call_after_a_move_with_the_jar_held(agent: &str, how: Move) {
    let mut held = a_tab_whose_jar_holds(agent);
    let mut proxy = Proxy::start(&held.dirs, &held.agent_env);
    proxy.send(INITIALIZE);
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send(INITIALIZED);
    let first_pid = i64::from(held.first.pid());
    assert_eq!(
        proxy.answering_spyc(2),
        Ok(first_pid),
        "premise: the spyc the tab is in answers"
    );
    if matches!(how, Move::Project) {
        open_a_second_project(&held.first, &held.dirs, &held.tab_socket, &mut held.left);
    }
    let holding = hold(&held.pause);
    let (_, moved) = move_away(&mut held, how);
    still_held(&held);

    // The agent's next call. The spyc the tab left answers it "not run", and
    // the proxy follows the held jar back to that spyc, which refuses the
    // replay; then the jar is let on. A reply first, with no refusal, ends
    // the wait too.
    proxy.send(
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"get_spyc_context\",\"arguments\":{}}}",
    );
    let (early, refusal_seen) = reply_or_logged(&held, &proxy, REFUSED);
    let reply = let_on_then_reply(holding, &mut proxy, early);
    let answered = context_in(reply.as_ref());
    taken_back(&held, moved);
    let after = proxy.answering_spyc(4);
    assert!(
        answered.starts_with(&format!("pid {moved},")),
        "{how:?}, {agent}: the agent's first call after the move, the jar still naming the \
         spyc it left ({first_pid}), was answered: {answered}"
    );
    assert!(
        refusal_seen,
        "premise: the proxy reached the spyc the tab left through the held jar"
    );
    assert_eq!(after, Ok(moved), "{how:?}, {agent}: the call after it");
}

#[test]
fn detach_tab_with_the_jar_held_the_first_call_is_the_new_spycs() {
    first_call_after_a_move_with_the_jar_held("claude", Move::Tab);
}

#[test]
fn detach_project_with_the_jar_held_the_first_call_is_the_new_spycs() {
    first_call_after_a_move_with_the_jar_held("codex", Move::Project);
}

/// What the spyc a tab moved to shows when it leaves the tab detached as
/// another spyc's (`pane::jar::take`'s `owned_elsewhere`), squeezed.
const LEFT_AS_ANOTHERS: &str = "isrunninginanotherspyc";

/// What it shows while it waits for the spyc the tab came from to let the
/// jar go (`pane::jar::take`'s `Holder::Predecessor`), squeezed.
const WAITS_FOR_THE_GIVER: &str = "Waitingforthespycthissessioncamefrom";

/// #2145, #2133: the jar a moved tab left, held as the spyc it left lets it
/// go, still names that spyc when the spyc the tab moved to asks for it. That
/// spyc waits for the jar to let go, never taking it for another spyc's, and
/// takes it once it does. The jar is let on only once the spyc the tab moved
/// to has said, on its own screen, what it made of the jar.
fn a_held_jar_is_waited_for_by_the_spyc_the_tab_moved_to(agent: &str, how: Move) {
    let mut held = a_tab_whose_jar_holds(agent);
    let first_pid = held.first.pid();
    if matches!(how, Move::Project) {
        open_a_second_project(&held.first, &held.dirs, &held.tab_socket, &mut held.left);
    }
    let holding = hold(&held.pause);
    let (name, moved) = move_away(&mut held, how);
    still_held(&held);
    let session = Spyc::start(&held.dirs, &["attach", &name]);
    held.left.0.push(session.pid());
    let mut shown = String::new();
    session.eventually(
        "the spyc the tab moved to says what it made of the held jar",
        || {
            // The screen, not the bytes: a frame skips each letter that the
            // tab's line before it had at the same place.
            shown = squeezed(&session.screen());
            shown.contains(LEFT_AS_ANOTHERS) || shown.contains(WAITS_FOR_THE_GIVER)
        },
    );
    holding.let_on();
    assert!(
        !shown.contains(LEFT_AS_ANOTHERS),
        "{how:?}, {agent}: the spyc the tab moved to ({moved}) left the tab detached as another \
         spyc's while the held jar named the spyc the tab left ({first_pid}): {shown}"
    );
    taken_back(&held, moved);
}

#[test]
fn detach_tab_with_the_jar_held_the_new_spyc_waits_for_the_jar() {
    a_held_jar_is_waited_for_by_the_spyc_the_tab_moved_to("claude", Move::Tab);
}

#[test]
fn detach_project_with_the_jar_held_the_new_spyc_waits_for_the_jar() {
    a_held_jar_is_waited_for_by_the_spyc_the_tab_moved_to("codex", Move::Project);
}

/// #2133: the jar a moved tab left, held for `held_for` as the spyc it left
/// lets it go, is taken back by the spyc the tab moved to once it is let on.
/// That spyc's own screen says whether it left the tab detached as another
/// spyc's, so a stranded tab fails the test on what it shows.
fn a_jar_held_for_a_while_is_taken_back(agent: &str, how: Move, held_for: Duration) {
    let mut held = a_tab_whose_jar_holds(agent);
    let first_pid = held.first.pid();
    if matches!(how, Move::Project) {
        open_a_second_project(&held.first, &held.dirs, &held.tab_socket, &mut held.left);
    }
    let holding = hold(&held.pause);
    let (name, moved) = move_away(&mut held, how);
    still_held(&held);
    std::thread::sleep(held_for);
    still_held(&held);
    holding.let_on();
    let session = Spyc::start(&held.dirs, &["attach", &name]);
    held.left.0.push(session.pid());
    let mut shown = String::new();
    session.eventually(
        "the spyc the tab moved to takes the jar back, or says it left the tab as another spyc's",
        || {
            shown = squeezed(&session.since_last_screen());
            shown.contains(LEFT_AS_ANOTHERS)
                || described(&held.tab_socket, "owner_pid") == Some(moved.to_string())
        },
    );
    assert!(
        !shown.contains(LEFT_AS_ANOTHERS),
        "{how:?}, {agent}: with the jar held {held_for:?} as the spyc the tab left ({first_pid}) \
         let it go, the spyc the tab moved to ({moved}) left the tab detached as another spyc's: \
         {shown}"
    );
    taken_back(&held, moved);
}

#[test]
fn detach_tab_with_the_jar_held_a_second_it_is_taken_back() {
    a_jar_held_for_a_while_is_taken_back("claude", Move::Tab, Duration::from_secs(1));
}

#[test]
fn detach_tab_with_the_jar_held_five_seconds_it_is_taken_back() {
    a_jar_held_for_a_while_is_taken_back("claude", Move::Tab, Duration::from_secs(5));
}

#[test]
fn detach_project_with_the_jar_held_a_second_it_is_taken_back() {
    a_jar_held_for_a_while_is_taken_back("codex", Move::Project, Duration::from_secs(1));
}

#[test]
fn detach_project_with_the_jar_held_five_seconds_it_is_taken_back() {
    a_jar_held_for_a_while_is_taken_back("codex", Move::Project, Duration::from_secs(5));
}

/// The pause point the spyc a tab leaves reaches once the moved session's
/// jar runs, before it hears so and lets the tab's jar go.
const JAR_STARTED: &str = "move.jar-started";

/// The pause point it reaches before it starts that jar.
const JAR_STARTING: &str = "move.jar-starting";

/// The test's end of the FIFO that holds a spyc at a pause point, opened
/// once the spyc stands there; dropped, it lets the spyc on.
type Pausing = mpsc::Receiver<std::io::Result<spyc_jar::pause::Gate>>;

/// Make the FIFO that holds the spyc the tab leaves at its pause point
/// `point`.
fn spyc_held_at(pause: &Path, point: &str) -> Pausing {
    let fifo = pause.join(point);
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let end = spyc_jar::pause::Gate::open(&fifo);
        let _ = std::fs::remove_file(&fifo);
        let _ = tx.send(end);
    });
    rx
}

/// Wait until the spyc the tab leaves stands at the pause point `point`,
/// held by `pausing` ([`spyc_held_at`]): the end that lets it on.
fn standing_at(held: &Held, pausing: &Pausing, point: &str) -> spyc_jar::pause::Gate {
    let mut end = None;
    held.first
        .eventually(&format!("the spyc the tab leaves held at {point}"), || {
            end = pausing.try_recv().ok();
            end.is_some()
        });
    end.unwrap().unwrap()
}

/// A proxy for the agent, initialized, whose first call the spyc the tab is
/// in answers.
fn a_proxy_the_first_spyc_answers(held: &Held) -> Proxy {
    let mut proxy = Proxy::start(&held.dirs, &held.agent_env);
    proxy.send(INITIALIZE);
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send(INITIALIZED);
    assert_eq!(
        proxy.answering_spyc(2),
        Ok(i64::from(held.first.pid())),
        "premise: the spyc the tab is in answers"
    );
    proxy
}

/// #2037: the spyc a tab leaves, held at `move.jar-started`: the moved
/// session's spyc runs, and the spyc the tab leaves has yet to hear so, the
/// tab's jar still its own. The agent's call then is answered "not run"
/// there, and the proxy follows the jar back to it, which refuses it, until
/// the jar is let go to the spyc the tab moved to, which answers the call.
/// It is never answered by the spyc the tab leaves as the tab's own. A reply
/// first, with no refusal, ends the wait too.
fn a_call_as_the_moved_sessions_jar_runs(agent: &str, how: Move) {
    let mut held = a_tab_hosting_paused_at(agent, false, Some(JAR_STARTED));
    let mut proxy = a_proxy_the_first_spyc_answers(&held);
    if matches!(how, Move::Project) {
        open_a_second_project(&held.first, &held.dirs, &held.tab_socket, &mut held.left);
    }
    let pausing = spyc_held_at(&held.pause, JAR_STARTED);
    let (_, moved) = move_away(&mut held, how);
    let end = standing_at(&held, &pausing, JAR_STARTED);
    still_held(&held);
    proxy.send(&context_call(3));
    let (early, refusal_seen) = reply_or_logged(&held, &proxy, REFUSED);
    drop(end);
    let answered = context_in(reply_after(&mut proxy, early).as_ref());
    taken_back(&held, moved);
    let after = proxy.answering_spyc(4);
    let first_pid = held.first.pid();
    assert!(
        answered.starts_with(&format!("pid {moved},")),
        "{how:?}, {agent}: with the spyc the tab leaves ({first_pid}) held at {JAR_STARTED} and \
         the moved session's spyc ({moved}) running, the agent's call was answered: {answered}"
    );
    assert!(
        refusal_seen,
        "premise: the proxy reached the spyc the tab leaves through the jar it still holds"
    );
    assert_eq!(after, Ok(moved), "{how:?}, {agent}: the call after it");
}

#[test]
fn detach_tab_a_call_as_the_moved_sessions_jar_runs_is_the_new_spycs() {
    a_call_as_the_moved_sessions_jar_runs("claude", Move::Tab);
}

#[test]
fn detach_project_a_call_as_the_moved_sessions_jar_runs_is_the_new_spycs() {
    a_call_as_the_moved_sessions_jar_runs("codex", Move::Project);
}

/// #2037: a move whose session's jar can't start (where it would be made is
/// a file, as in `tests/handover_faults.rs`'s `move_kept`), the spyc the tab
/// is in held at `move.jar-starting`. The agent's call then is answered
/// "not run" there, and the proxy follows the jar back to it, which refuses
/// it while the move is under way. Once the jar has failed to start the tab
/// stays, and that spyc answers the call for the tab, with no error, and the
/// call after it.
fn a_call_as_a_move_that_fails_starts(agent: &str, how: Move) {
    let mut held = a_tab_hosting_paused_at(agent, false, Some(JAR_STARTING));
    let mut proxy = a_proxy_the_first_spyc_answers(&held);
    if matches!(how, Move::Project) {
        open_a_second_project(&held.first, &held.dirs, &held.tab_socket, &mut held.left);
    }
    let sessions = held.dirs.runtime.join("spyc/sessions");
    if sessions.is_dir() {
        std::fs::remove_dir(&sessions).unwrap();
    }
    std::fs::write(&sessions, "").unwrap();
    let pausing = spyc_held_at(&held.pause, JAR_STARTING);
    type_the_move(&held, how);
    let end = standing_at(&held, &pausing, JAR_STARTING);
    proxy.send(&context_call(3));
    let (early, refusal_seen) = reply_or_logged(&held, &proxy, REFUSED);
    drop(end);
    let answered = context_in(reply_after(&mut proxy, early).as_ref());
    held.first
        .eventually("the spyc says the moved session didn't start", || {
            held.first.shows("didn't start")
        });
    let after = context(&mut proxy, 4);
    let first_pid = held.first.pid();
    for (which, answered) in [
        ("the call as it started", &answered),
        ("the call after it", &after),
    ] {
        assert!(
            answered.starts_with(&format!("pid {first_pid},")) && !answered.contains("pane none"),
            "{how:?}, {agent}: a move whose session's jar didn't start, {which} was answered: \
             {answered}"
        );
    }
    still_held(&held);
    assert!(
        refusal_seen,
        "premise: the spyc the tab is in refused the proxy while the move was under way"
    );
}

#[test]
fn detach_tab_that_fails_a_call_as_it_starts_is_the_spyc_it_stays_ins() {
    a_call_as_a_move_that_fails_starts("claude", Move::Tab);
}

#[test]
fn detach_project_that_fails_a_call_as_it_starts_is_the_spyc_it_stays_ins() {
    a_call_as_a_move_that_fails_starts("codex", Move::Project);
}

/// A proxy the agent starts as its tab moves (a new session, or `/mcp`
/// reconnecting), the held jar still naming the spyc the tab left: that spyc
/// refuses the proxy's `initialize`, and with no answered `initialize` to
/// replay, the proxy sends its own as the follow's bind, passing that spyc
/// again until the jar lets go. The `initialize` is answered by the spyc the
/// tab moved to, and so is the first call.
#[test]
fn detach_tab_with_the_jar_held_a_new_proxys_initialize_is_the_new_spycs() {
    let mut held = a_tab_whose_jar_holds("claude");
    let holding = hold(&held.pause);
    let (_, moved) = move_away(&mut held, Move::Tab);
    still_held(&held);
    let mut proxy = Proxy::start(&held.dirs, &held.agent_env);
    proxy.send(INITIALIZE);
    let (early, passed_by) = reply_or_logged(&held, &proxy, PASSED_BY);
    let init = let_on_then_reply(holding, &mut proxy, early);
    taken_back(&held, moved);
    proxy.send(INITIALIZED);
    let call = proxy.answering_spyc(2);
    assert!(
        init.as_ref().is_some_and(|r| r.get("result").is_some()),
        "the new proxy's initialize, the held jar naming the spyc the tab left: {init:?}"
    );
    assert!(
        passed_by,
        "premise: the proxy reached the spyc the tab left through the held jar"
    );
    assert_eq!(call, Ok(moved), "its first call");
}

/// A tab that leaves by `:detach tab` and comes back by `:attach tab`: the
/// spyc it left answers its agent's calls again, for its pane, and so it
/// does for a proxy the agent starts once the tab is back.
#[test]
fn a_tab_that_comes_back_is_answered_for_its_pane_where_it_came_back() {
    let mut held = a_tab_hosting("claude", false);
    let first_pid = i64::from(held.first.pid());
    let mut proxy = Proxy::start(&held.dirs, &held.agent_env);
    proxy.send(INITIALIZE);
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send(INITIALIZED);
    let (name, moved) = move_away(&mut held, Move::Tab);
    taken_back(&held, moved);
    let away = context(&mut proxy, 3);
    held.first
        .type_keys(format!(":attach tab {name}\r").as_bytes());
    taken_back(&held, first_pid);
    // The call as the tab comes back may be one the spyc it went to read as
    // it let go, whose outcome is unknown (#1989); the next is the first's.
    let back = context(&mut proxy, 4);
    let next = context(&mut proxy, 5);
    let mut fresh = Proxy::start(&held.dirs, &held.agent_env);
    fresh.send(INITIALIZE);
    assert!(fresh.reply().is_some(), "the new proxy initialized");
    fresh.send(INITIALIZED);
    let fresh_call = context(&mut fresh, 2);
    assert!(away.starts_with(&format!("pid {moved},")), "away: {away}");
    assert!(!back.contains("pane none"), "as it came back: {back}");
    for (which, answered) in [
        ("the next call", &next),
        ("a new proxy's call", &fresh_call),
    ] {
        assert!(
            answered.starts_with(&format!("pid {first_pid},")) && !answered.contains("pane none"),
            "{which} once the tab came back: {answered}"
        );
    }
}

/// A tab that comes back by `:attach tab`, the spyc it left held once it has
/// let every jar go and before it quits (`release.let-go`, #2155): the
/// agent's call then is answered for its pane by the spyc it came back to,
/// never refused there as a call of a project that has closed.
#[test]
fn a_call_as_the_spyc_a_tab_left_quits_is_answered_where_it_came_back() {
    let pauses = tempfile::tempdir().unwrap();
    let mut held = a_tab_hosting_env(
        "claude",
        false,
        &[
            ("SPYC_PAUSE", "release.let-go".as_ref()),
            ("SPYC_PAUSE_DIR", pauses.path().as_os_str()),
        ],
    );
    let first_pid = i64::from(held.first.pid());
    let fifo = pauses.path().join("release.let-go");
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo");
    let mut proxy = Proxy::start(&held.dirs, &held.agent_env);
    proxy.send(INITIALIZE);
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send(INITIALIZED);
    let (name, moved) = move_away(&mut held, Move::Tab);
    taken_back(&held, moved);
    let away = context(&mut proxy, 3);
    held.first
        .type_keys(format!(":attach tab {name}\r").as_bytes());
    let quitting = held_at(&held.first, fifo);
    taken_back(&held, first_pid);
    let next = context(&mut proxy, 4);
    drop(quitting);
    assert!(away.starts_with(&format!("pid {moved},")), "away: {away}");
    assert!(
        next.starts_with(&format!("pid {first_pid},")) && !next.contains("pane none"),
        "the call as the spyc the tab left quits, its jars let go: {next}"
    );
}

/// The same call a step earlier (#2164): every jar let go and the context
/// files still there (`release.severed`). The spyc the tab left marks its
/// panes moved before it lets a jar go, so the call is answered by the spyc
/// that has the tab by then.
#[test]
fn a_call_as_the_spyc_a_tab_left_lets_its_jars_go_is_answered_where_it_came_back() {
    let (pauses, fifo) = pause_at("release.severed");
    let mut held = a_tab_hosting_env("claude", false, &pausing(&pauses, "release.severed"));
    let first_pid = i64::from(held.first.pid());
    let mut proxy = initialized(&held);
    let (name, moved) = move_away(&mut held, Move::Tab);
    taken_back(&held, moved);
    let away = context(&mut proxy, 3);
    held.first
        .type_keys(format!(":attach tab {name}\r").as_bytes());
    let letting_go = held_at(&held.first, fifo);
    taken_back(&held, first_pid);
    let next = context(&mut proxy, 4);
    drop(letting_go);
    assert!(away.starts_with(&format!("pid {moved},")), "away: {away}");
    assert!(
        next.starts_with(&format!("pid {first_pid},")) && !next.contains("pane none"),
        "the call as the spyc the tab left lets its jars go: {next}"
    );
}

/// What a spyc logs before it answers a call "not run" on a connection whose
/// pane it marked moved (`src/mcp/server.rs`).
const NOT_RUN: &str = "its pane moved to another spyc; answered \"not run\"";

/// What a proxy logs once it has a spyc's "not run" answer to a call, which
/// it then sends on (`src/mcp/proxy.rs`).
const HEARD_NOT_RUN: &str = "the spyc didn't run a request, as its pane moved";

/// A `^d`, the spyc it leaves held once it has let its jars go and before it
/// ends (`detach.says`, #2163): the agent's call then, on the connection it
/// has to that spyc, is answered for its pane by the session jar's spyc.
#[test]
fn a_call_as_ctrl_d_lets_the_jars_go_is_answered_by_the_session_jars_spyc() {
    let (pauses, fifo) = pause_at("detach.says");
    let mut held = a_tab_hosting_env("claude", false, &pausing(&pauses, "detach.says"));
    let first_pid = i64::from(held.first.pid());
    let mut proxy = initialized(&held);
    let before = context(&mut proxy, 2);
    held.first.type_keys(b"\x04\x04");
    let leaving = held_at(&held.first, fifo);
    let (_, socket) = session_jar(&held.dirs).expect("the session's jar runs");
    if let Some(jar) = described(&socket, "pid").and_then(|p| p.parse().ok()) {
        held.left.0.push(jar);
    }
    let own: i32 = described(&socket, "program_pid").unwrap().parse().unwrap();
    held.left.0.push(own);
    proxy.send(&context_call(3));
    let (early, passed_on) = reply_or_logged(&held, &proxy, NOT_RUN);
    let answered = context_in(reply_after(&mut proxy, early).as_ref());
    drop(leaving);
    assert!(
        before.starts_with(&format!("pid {first_pid},")),
        "premise: the spyc the tab is in answers: {before}"
    );
    assert!(
        answered.starts_with(&format!("pid {own},")) && !answered.contains("pane none"),
        "the call as the ^d let the jars go: {answered}"
    );
    assert!(passed_on, "premise: the call reached the spyc that leaves");
    taken_back(&held, i64::from(own));
}

/// An `:upgrade` in the session's own jar, the old image held once it has let
/// its jars go and before it runs the new one (`upgrade.exec`, #2163): the
/// agent's call then is answered for its pane by the new image, at the same
/// pid, once that has taken the tab back.
#[test]
fn a_call_as_an_upgrade_lets_the_jars_go_is_answered_by_the_upgraded_spyc() {
    let bin = tempfile::tempdir_in("/tmp").unwrap();
    let built = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let spyc = bin.path().join("spyc");
    copy_program(built, &spyc).unwrap();
    copy_program(
        built.with_file_name("spyc-jar"),
        bin.path().join("spyc-jar"),
    )
    .unwrap();
    let (pauses, fifo) = pause_at("upgrade.exec");
    let env = pausing(&pauses, "upgrade.exec");
    let mut held = a_tab_hosting_from(&spyc, "claude", false, None, &env);
    let (name, _, own) = detach_plain(&mut held.first, &held.dirs, &mut held.left);
    let own: i64 = own.parse().unwrap();
    taken_back(&held, own);
    let mut proxy = initialized(&held);
    let before = context(&mut proxy, 2);
    let attached = Spyc::start_from(&spyc, &held.dirs, &["attach", &name]);
    held.left.0.push(attached.pid());
    attached.eventually("the session drawn", || {
        attached.since_last_screen().contains(&name)
    });
    // An install: a new file at the path, run once so macOS has scanned it.
    let next = bin.path().join("spyc.new");
    copy_program(built, &next).unwrap();
    std::fs::rename(&next, &spyc).unwrap();
    let _ = std::process::Command::new(&spyc)
        .arg("--version")
        .fork_output();
    attached.type_keys(b":upgrade\r");
    let between = held_at(&attached, fifo);
    proxy.send(&context_call(3));
    // The `exec` ends the thread that answers, so the old image goes on only
    // once the proxy has its answer: `NOT_RUN` is logged before that is sent.
    let (early, passed_on) = reply_or_logged(&held, &proxy, HEARD_NOT_RUN);
    drop(between);
    let answered = context_in(reply_after(&mut proxy, early).as_ref());
    assert!(
        before.starts_with(&format!("pid {own},")),
        "premise: the session's spyc answers: {before}"
    );
    assert!(
        answered.starts_with(&format!("pid {own},")) && !answered.contains("pane none"),
        "the call as the upgrade let the jars go: {answered}\n{}",
        what_was_logged(&held.dirs)
    );
    assert!(passed_on, "premise: the call reached the old image");
    taken_back(&held, own);
}

/// What the spycs and the proxies under `dirs` logged, for a failure to
/// show: `mcp.log`, one file they all append to, so its lines are in the order
/// things happened; each session's events; the proxy's standard error.
fn what_was_logged(dirs: &Dirs) -> String {
    let state = dirs.state.join("spyc");
    let mut files = vec![state.join("mcp.log")];
    let events = std::fs::read_dir(state.join("events"));
    files.extend(events.into_iter().flatten().flatten().map(|e| e.path()));
    files.push(dirs.state.join("proxy.stderr"));
    files
        .iter()
        .map(|file| {
            let said = std::fs::read(file).unwrap_or_default();
            let name = file.file_name().unwrap().to_string_lossy();
            format!("== {name}\n{}", String::from_utf8_lossy(&said))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A directory for a spyc's pause points, and the FIFO that holds it at
/// `point`.
fn pause_at(point: &str) -> (tempfile::TempDir, PathBuf) {
    let pauses = tempfile::tempdir().unwrap();
    let fifo = pauses.path().join(point);
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo");
    (pauses, fifo)
}

/// The environment of a spyc held at `point` by the FIFO [`pause_at`] made.
fn pausing<'a>(
    pauses: &'a tempfile::TempDir,
    point: &'a str,
) -> [(&'static str, &'a std::ffi::OsStr); 2] {
    [
        ("SPYC_PAUSE", point.as_ref()),
        ("SPYC_PAUSE_DIR", pauses.path().as_os_str()),
    ]
}

/// A proxy of the agent's in `held`'s tab, its `initialize` answered.
fn initialized(held: &Held) -> Proxy {
    let mut proxy = Proxy::start(&held.dirs, &held.agent_env);
    proxy.send(INITIALIZE);
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send(INITIALIZED);
    proxy
}

/// A tab that `:attach tab` would bring back, the handover unconfirmed: the
/// spyc it moved to, its answer to `spyc/release` held at `release.answer`
/// past its wait (cut to a second), keeps the tab (#2155). The agent's next
/// call is answered there, for its pane, never "not run".
#[test]
fn a_call_after_an_unconfirmed_attach_is_answered_where_the_tab_stayed() {
    let pauses = tempfile::tempdir().unwrap();
    let mut held = a_tab_hosting_env(
        "claude",
        false,
        &[
            ("SPYC_PAUSE", "release.answer".as_ref()),
            ("SPYC_PAUSE_DIR", pauses.path().as_os_str()),
            ("SPYC_RELEASE_ANSWER_WAIT_MS", "1000".as_ref()),
        ],
    );
    let fifo = pauses.path().join("release.answer");
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo");
    let mut proxy = Proxy::start(&held.dirs, &held.agent_env);
    proxy.send(INITIALIZE);
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send(INITIALIZED);
    let (name, moved) = move_away(&mut held, Move::Tab);
    taken_back(&held, moved);
    let away = context(&mut proxy, 3);
    held.first
        .type_keys(format!(":attach tab {name}\r").as_bytes());
    let answering = held_at(&held.first, fifo);
    let log = held.dirs.state.join(format!("spyc/stderr/{moved}.log"));
    held.first
        .eventually("the spyc the tab moved to keeps it", || {
            std::fs::read_to_string(&log).is_ok_and(|l| l.contains("wasn't confirmed"))
        });
    let next = context(&mut proxy, 4);
    drop(answering);
    assert!(away.starts_with(&format!("pid {moved},")), "away: {away}");
    assert!(
        next.starts_with(&format!("pid {moved},")) && !next.contains("pane none"),
        "the call once the spyc the tab moved to kept it: {next}"
    );
}

/// Wait until the spyc that opens `fifo` to read stands at its pause point:
/// the test's open of it to write returns then. Dropping the file lets that
/// spyc go on.
fn held_at(waiting: &Spyc, fifo: PathBuf) -> spyc_jar::pause::Gate {
    let what = format!(
        "a spyc stands at {}",
        fifo.file_name().unwrap().to_string_lossy()
    );
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(spyc_jar::pause::Gate::open(&fifo));
    });
    let mut opened = None;
    waiting.eventually(&what, || {
        opened = rx.try_recv().ok();
        opened.is_some()
    });
    opened.unwrap().unwrap()
}
