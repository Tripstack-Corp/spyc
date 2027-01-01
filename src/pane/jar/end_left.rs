//! Ending the program a start was to take back, or to end first, when that
//! start has gone without it: its tab closed, or spyc quits. It goes through
//! the jar the program runs in, by its socket and token, so it needs nothing
//! of the `spyc-jar` a start waits for (#1926).
//!
//! It ends only the program the start was for: a jar that is another process
//! than the record names is left alone, and so is one another spyc owns. It is
//! asked, then killed after a grace, as a landed tab's is, a shell and one that is
//! stopped too (`pty_host::ending`).
//!
//! A silent jar is asked again for [`END_HELD_WAIT`], past the longest a
//! running one answers nothing, while spyc runs on; a spyc that leaves waits
//! no longer than for a landed tab's: the grace and [`EXIT_WAIT`]. Running
//! out is an error that says why, for the tab to be named by.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Context;
use spyc_jar::client::{Client, Refusal, met_in};
use spyc_jar::proto::{self, JarSignal, Msg, reason};

use super::Asks;
use super::link::EXIT_WAIT;
use super::take::{Holder, LET_GO_POLL, OwnedElsewhere, holder_at_most};
use super::{END_HELD_WAIT, JarProcess, PING_EVERY, held, place, program_runs, runs, tokens};

/// The jar a start was to ask first, whose program is to end with its tab.
#[derive(Debug, Clone)]
pub struct LeftJar {
    pub socket: PathBuf,
    /// That jar as a process, when the record names it.
    pub process: Option<JarProcess>,
    /// Its program, when the record names it.
    pub program: Option<JarProcess>,
    /// Where this spyc keeps its jars' tokens.
    pub tokens: PathBuf,
    /// What asks its program to end (`PtyHost::asks`).
    pub asks: Asks,
    token: Kept,
}

/// The token a jar had as its record was made, none where there was none.
#[derive(Clone)]
struct Kept(Option<Vec<u8>>);

/// Never what it is: a record may be printed.
impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "kept" } else { "none" })
    }
}

impl LeftJar {
    /// The jar at `socket`, whose token is kept in `tokens`: as a process, and
    /// its program, when the record names them.
    ///
    /// SPYC-TRAP(jar-never-twice): its token is read now. A jar starts its program
    /// at an owner's hello, and by the time this one's end is asked for the tab's
    /// next start may have another at the same path, which refuses this token.
    /// Where the record names no process nothing else tells the two apart.
    pub fn new(
        socket: PathBuf,
        process: Option<JarProcess>,
        program: Option<JarProcess>,
        tokens: PathBuf,
    ) -> Self {
        Self {
            token: Kept(tokens::load_in(&tokens, &socket)),
            socket,
            process,
            program,
            tokens,
            asks: Asks::ANY,
        }
    }

    /// This jar, its tab running `command`.
    pub fn running(mut self, command: &str) -> Self {
        self.asks = Asks::of(command);
        self
    }

    /// End its program, given `grace` once asked: whether it has ended, and
    /// not when another spyc's or another process's jar was left alone. An
    /// error when its end wasn't seen, and why. `leaving` says since when
    /// spyc has waited for it to leave.
    pub fn end_its_program(
        &self,
        grace: Duration,
        leaving: impl Fn() -> Option<Instant>,
    ) -> anyhow::Result<bool> {
        let start = Instant::now();
        let due = || {
            leaving().map_or(start + END_HELD_WAIT, |since| {
                (since.max(start) + grace + EXIT_WAIT).min(start + END_HELD_WAIT)
            })
        };
        let mut last = None;
        while self.held() {
            let left = due().saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(last.map_or_else(
                    || anyhow::anyhow!("it didn't answer"),
                    |e: anyhow::Error| e.context("it didn't answer"),
                ));
            }
            let token = (self.token.0.as_deref()).context("this spyc has no token for it")?;
            let wait = left.min(EXIT_WAIT);
            match place::connect_owner_at_most(&self.tokens, &self.socket, wait, token) {
                Ok((client, _)) if !self.is_its(&client) => return Ok(false),
                Ok((client, welcome)) => match end_through(client, &welcome, self.asks, grace) {
                    Ok(()) => return Ok(true),
                    Err(e) if met_in(&e).is_some() => return Err(e),
                    Err(e) => last = Some(e),
                },
                Err(e) if met_in(&e).is_some() => return Err(e),
                // It has gone, whatever answers at its path now.
                Err(_) if self.replaced() => break,
                Err(e) => match e.downcast_ref::<Refusal>().map(|r| r.reason) {
                    Some(reason::OWNER_PRESENT) => match holder_at_most(&self.socket, wait) {
                        Some(Holder::Other(_)) => return Ok(false),
                        Some(Holder::NoWord(pid)) => return Err(OwnedElsewhere(pid).into()),
                        Some(Holder::Met(met)) => return Err(met.into()),
                        // This spyc's own connection, or one on its way out.
                        _ => last = Some(e),
                    },
                    Some(_) => return Err(e),
                    None => last = Some(e),
                },
            }
            std::thread::sleep(LET_GO_POLL);
        }
        // A jar that goes as its program ends has reaped it.
        anyhow::ensure!(
            self.program.is_none_or(|p| !program_runs(p)),
            "it has gone, and its program runs on"
        );
        Ok(true)
    }

    /// Whether the jar the record names may still hold the program.
    fn held(&self) -> bool {
        self.process.is_none_or(runs)
            && held(Some(&self.socket), self.process).is_some()
            && !self.replaced()
    }

    /// Whether another start keeps its token there, which it does only once it
    /// has seen this jar gone ([`super::start_token`]).
    fn replaced(&self) -> bool {
        let its = |now: Vec<u8>| self.token.0.as_ref().is_none_or(|token| now == *token);
        !tokens::load_in(&self.tokens, &self.socket).is_none_or(its)
    }

    /// Whether `client` reached the jar the record names: another may have
    /// its socket since.
    fn is_its(&self, client: &Client) -> bool {
        let peer = client.peer_pid().ok().filter(|pid| *pid != 0);
        self.process
            .is_none_or(|p| peer.is_none_or(|pid| pid == p.pid))
    }
}

/// End the program of the jar `client` owns, which `welcome`d it, and see its
/// exit.
fn end_through(
    mut client: Client,
    welcome: &Msg,
    asks: Asks,
    grace: Duration,
) -> anyhow::Result<()> {
    // From the newest byte: only the exit matters now.
    // SPYC-TRAP(new-owner-caught-up): the ack, which the jar takes as its
    // newest byte, has it read on to that exit.
    client.send(&Msg::Replay { from: u64::MAX })?;
    client.send(&Msg::Ack { offset: u64::MAX })?;
    let until = Instant::now() + grace + EXIT_WAIT;
    // A jar stopped partway through a frame holds nobody past that.
    client.rest_by(until);
    let asks = match asks_for(&mut client, welcome, asks, grace) {
        Ok(Some(asks)) => asks,
        Ok(None) => return Ok(()),
        Err(e) => {
            // As below.
            let _ = tell(&client, JarSignal::Kill);
            return Err(e);
        }
    };
    // In one write, as `Signals::send_each`: this spyc may go, having sent all or none.
    let frame = |signal: &JarSignal| {
        proto::encode(&Msg::Signal {
            signal: *signal as i32,
        })
    };
    client.send_raw(&asks.iter().flat_map(frame).collect::<Vec<u8>>())?;
    let mut sent = Instant::now();
    let mut kill_at = Some(sent + grace);
    while Instant::now() < until {
        if kill_at.is_some_and(|at| Instant::now() >= at) {
            kill_at = None;
            tell(&client, JarSignal::Kill)?;
        }
        if sent.elapsed() >= PING_EVERY {
            client.send(&Msg::Ping { n: 0 })?;
            sent = Instant::now();
        }
        let heard = client.recv(LET_GO_POLL);
        if heard.is_err() && kill_at.is_some() {
            // Before the connection goes: a jar that goes on reads it.
            let _ = tell(&client, JarSignal::Kill);
        }
        if let Some(msg) = heard?
            && is_the_exit(&client, &msg)?
        {
            return Ok(());
        }
    }
    anyhow::bail!("its program was told to end, and no exit came")
}

/// What asks the program of the jar that `welcome`d to end, of `asks`, the jar given
/// `wait` for each thing it is asked first: which group is in front, where that may
/// matter, and whether the program is stopped. The front comes first: the jar says that
/// once, and it would be lost on the wait for the other. `None` once it has ended.
fn asks_for(
    client: &mut Client,
    welcome: &Msg,
    asks: Asks,
    wait: Duration,
) -> anyhow::Result<Option<Vec<JarSignal>>> {
    let itself = if asks.by_front(true) {
        match front_of(client, wait)? {
            Front::Ended => return Ok(None),
            Front::Group(group) if group != 0 => Some(leads(welcome, group)),
            Front::Group(_) | Front::Unsaid => None,
        }
    } else {
        None
    };
    let stopped = is_stopped(client, welcome, wait)?;
    Ok(stopped.map(|stopped| asks.given_to(itself, stopped)))
}

/// Whether the program is stopped, by its jar's description of itself, waited for at
/// most `wait`; "can't tell" is no. `None` once it has ended.
fn is_stopped(client: &mut Client, welcome: &Msg, wait: Duration) -> anyhow::Result<Option<bool>> {
    let until = Instant::now() + wait;
    client.send(&Msg::Describe)?;
    while Instant::now() < until {
        match client.recv(LET_GO_POLL)? {
            Some(Msg::Description { fields }) => {
                let program = match welcome {
                    Msg::Welcome { child_pid, .. } => Some(*child_pid).filter(|pid| *pid != 0),
                    _ => None,
                };
                return Ok(Some(super::kitty_owner::stopped(&fields, program)));
            }
            Some(msg) if is_the_exit(client, &msg)? => return Ok(None),
            Some(_) | None => {}
        }
    }
    Ok(Some(false))
}

fn tell(client: &Client, signal: JarSignal) -> anyhow::Result<()> {
    Ok(client.send(&Msg::Signal {
        signal: signal as i32,
    })?)
}

/// Whether `msg` is the program's exit, acknowledged; output is too, as read.
fn is_the_exit(client: &Client, msg: &Msg) -> anyhow::Result<bool> {
    match msg {
        Msg::Exited { .. } => {
            // A jar already gone needs no ack.
            let _ = client.send(&Msg::AckExit);
            Ok(true)
        }
        Msg::Output { offset, bytes } => {
            client.send(&Msg::Ack {
                offset: offset + bytes.len() as u64,
            })?;
            Ok(false)
        }
        _ => Ok(false),
    }
}

/// Whether `group` is the one the program of the jar that `welcome`d leads.
const fn leads(welcome: &Msg, group: u32) -> bool {
    matches!(welcome, Msg::Welcome { child_pid, .. } if *child_pid == group && group != 0)
}

enum Front {
    Group(u32),
    /// The jar didn't say in time.
    Unsaid,
    /// The program ended first.
    Ended,
}

/// Which group is in front of the terminal now, waited for at most `wait`: by
/// the answer to a second ping, sent once the first is answered, the jar has
/// said it (`front.rs`).
fn front_of(client: &mut Client, wait: Duration) -> anyhow::Result<Front> {
    let until = Instant::now() + wait;
    let mut group = 0;
    let mut ping = 1;
    client.send(&Msg::Ping { n: ping })?;
    while Instant::now() < until {
        match client.recv(LET_GO_POLL)? {
            Some(Msg::Foreground { pgid }) => group = pgid,
            Some(Msg::Pong { n }) if n == ping && ping == 2 => return Ok(Front::Group(group)),
            Some(Msg::Pong { n }) if n == ping => {
                ping = 2;
                client.send(&Msg::Ping { n: ping })?;
            }
            Some(msg) if is_the_exit(client, &msg)? => return Ok(Front::Ended),
            Some(_) | None => {}
        }
    }
    Ok(Front::Unsaid)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    use spyc_jar::proto::{self, Role};

    use super::super::test_dir::TestDir;
    use super::super::tests::place_in;
    use super::*;

    /// Which frame the jar stops partway through.
    #[derive(Clone, Copy, Debug)]
    enum StopsIn {
        Welcome,
        /// Asked who owns it, once it has refused a second owner.
        Description,
        Exit,
    }

    fn welcome() -> Msg {
        Msg::Welcome {
            version: proto::VERSION,
            child_pid: 0,
            head: 0,
            base: 0,
            rows: 24,
            cols: 80,
        }
    }

    /// A jar on `listener` that writes half of a frame and stops, its
    /// connections open, until `stop`. What it had been sent by then comes
    /// back, as it reads it once it goes on.
    fn jar_that_stops(
        listener: UnixListener,
        at: StopsIn,
        stop: Arc<AtomicBool>,
    ) -> std::thread::JoinHandle<Vec<Msg>> {
        let half = |conn: &mut UnixStream, msg: &Msg| {
            let frame = proto::encode(msg);
            conn.write_all(&frame[..frame.len() / 2])
        };
        std::thread::spawn(move || {
            let mut heard = Vec::new();
            for conn in listener.incoming() {
                if stop.load(SeqCst) {
                    break;
                }
                let Ok(mut conn) = conn else { continue };
                let Ok(Some(Msg::Hello { role, .. })) = proto::read_msg(&mut conn) else {
                    continue;
                };
                let _ = match (at, role) {
                    (StopsIn::Welcome, _) => half(&mut conn, &welcome()),
                    (StopsIn::Description, Role::Owner) => {
                        let refused = Msg::Refused {
                            reason: reason::OWNER_PRESENT,
                            why: "it has an owner".into(),
                        };
                        proto::write_msg(&mut conn, &refused)
                    }
                    (StopsIn::Description, _) => {
                        let fields = vec![("owner".into(), "connected".into())];
                        proto::write_msg(&mut conn, &welcome())
                            .and_then(|()| half(&mut conn, &Msg::Description { fields }))
                    }
                    (StopsIn::Exit, _) => {
                        let exited = Msg::Exited {
                            code: 0,
                            signaled: false,
                        };
                        proto::write_msg(&mut conn, &welcome())
                            .and_then(|()| half(&mut conn, &exited))
                    }
                };
                while let Ok(Some(msg)) = proto::read_msg(&mut conn) {
                    heard.push(msg);
                }
            }
            heard
        })
    }

    /// Stops the jar at its socket as it drops, a failed test's included, so
    /// the directory's end asks nothing of it.
    struct StopsJar(std::path::PathBuf, Arc<AtomicBool>);

    impl Drop for StopsJar {
        fn drop(&mut self) {
            self.1.store(true, SeqCst);
            let _ = UnixStream::connect(&self.0);
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// A spyc that leaves asks such a jar to end its program: whether it was
    /// told to be killed, once the end is given up as not seen.
    fn killed_at_a_jar_that_stops(at: StopsIn) -> bool {
        let dir = TestDir::new("jl");
        let place = place_in(dir.path(), "/nonexistent".into());
        place.prepare().unwrap();
        let socket = place.socket("llll");
        tokens::save(&place, &socket, b"t").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let jar = jar_that_stops(UnixListener::bind(&socket).unwrap(), at, stop.clone());
        let stops = StopsJar(socket.clone(), stop);
        let left = LeftJar::new(socket, None, None, place.tokens);
        let closes = crate::pane::Closes::default();
        closes.end_in_its_jar("tab x".into(), left);
        closes.leaving();
        crate::patience::until(
            &format!("the end to give up on a jar stopped in its {at:?}"),
            LET_GO_POLL,
            || closes.going().is_empty(),
        );
        drop(stops);
        assert_eq!(closes.wait().len(), 1, "seen to end");
        let kill = JarSignal::Kill as i32;
        (jar.join().unwrap().iter()).any(|m| matches!(m, Msg::Signal { signal } if *signal == kill))
    }

    #[test]
    fn a_jar_stopped_in_its_welcome_holds_no_quit() {
        assert!(!killed_at_a_jar_that_stops(StopsIn::Welcome));
    }

    #[test]
    fn a_jar_stopped_as_it_says_who_owns_it_holds_no_quit() {
        assert!(!killed_at_a_jar_that_stops(StopsIn::Description));
    }

    /// The kill waits in the connection, for a jar that goes on to carry out.
    #[test]
    fn a_jar_stopped_in_its_exit_holds_no_quit_and_has_the_kill() {
        assert!(killed_at_a_jar_that_stops(StopsIn::Exit));
    }

    /// A jar that has gone while its program, another user's, runs on hasn't
    /// ended it, and the tab's end says so.
    #[test]
    fn a_program_that_runs_on_as_another_user_isnt_said_to_have_ended() {
        let Some(program) = crate::proc_group::other_user_tests::others_program() else {
            return;
        };
        let dir = TestDir::new("jl");
        let left = LeftJar::new(
            dir.path().join("gone.sock"),
            Some(super::super::test_dir::gone_jar()),
            Some(program),
            dir.path().join("tokens"),
        )
        .running("sudo make");
        let why = match left.end_its_program(Duration::ZERO, || None) {
            Ok(ended) => panic!("it runs on, and nothing said so: {ended}"),
            Err(why) => why.to_string(),
        };
        assert!(why.contains("its program runs on"), "{why}");
    }

    /// The tab's next jar, on `listener`, whose token is `next`: it starts its
    /// program at an owner's hello, and ends it at a kill. Whether it was asked,
    /// and told to end, once `stop` is set.
    fn next_jar(
        listener: UnixListener,
        stop: Arc<AtomicBool>,
    ) -> std::thread::JoinHandle<(bool, bool)> {
        std::thread::spawn(move || {
            let (mut asked, mut killed) = (false, false);
            for conn in listener.incoming() {
                if stop.load(SeqCst) {
                    break;
                }
                let Ok(mut conn) = conn else { continue };
                let Ok(Some(Msg::Hello { role, token, .. })) = proto::read_msg(&mut conn) else {
                    continue;
                };
                if role != Role::Owner || token != b"next" {
                    continue;
                }
                asked = true;
                let _ = proto::write_msg(&mut conn, &welcome());
                while let Ok(Some(msg)) = proto::read_msg(&mut conn) {
                    if matches!(msg, Msg::Signal { signal } if signal == JarSignal::Kill as i32) {
                        killed = true;
                        let exited = Msg::Exited {
                            code: 9,
                            signaled: true,
                        };
                        let _ = proto::write_msg(&mut conn, &exited);
                    }
                }
            }
            (asked, killed)
        })
    }

    /// The tab's last jar goes as its end is asked for, seen to run, and the tab's
    /// next start has another at the same path: that one is asked nothing, or it
    /// would run its program for a start that may give it up; and nothing it runs
    /// is ended. So too where the record names no process of the last one, which
    /// nothing but its token then tells from the next.
    #[test]
    fn the_end_of_the_last_jar_leaves_the_next_one_alone() {
        use crate::fork_lock::Fork as _;
        use std::os::unix::process::CommandExt as _;
        for named in [true, false] {
            let dir = TestDir::new("place");
            let place = place_in(dir.path(), PathBuf::from("no-jar"));
            place.prepare().unwrap();
            let socket = place.socket("tab");
            tokens::save(&place, &socket, b"last").unwrap();
            let mut last = std::process::Command::new("cat")
                .process_group(0)
                .stdin(std::process::Stdio::piped())
                .fork_spawn()
                .unwrap();
            let listens = std::cell::RefCell::new(Some(UnixListener::bind(&socket).unwrap()));
            let process = super::super::process_of(last.id()).filter(|_| named);
            let left = LeftJar::new(socket.clone(), process, None, place.tokens.clone());
            assert!(left.held(), "premise: its last jar runs");
            let stop = Arc::new(AtomicBool::new(false));
            let next = std::cell::RefCell::new(None);
            let last = std::cell::RefCell::new(&mut last);
            // Asked once it has seen the last jar run.
            let ended = left.end_its_program(Duration::ZERO, || {
                next.borrow_mut().get_or_insert_with(|| {
                    last.borrow_mut().kill().unwrap();
                    last.borrow_mut().wait().unwrap();
                    drop(listens.take());
                    std::fs::remove_file(&socket).unwrap();
                    tokens::save(&place, &socket, b"next").unwrap();
                    super::super::start_mark::mark_start(&place, &socket, "tab", Vec::new())
                        .unwrap()
                        .keep();
                    next_jar(UnixListener::bind(&socket).unwrap(), stop.clone())
                });
                None
            });
            let next = next.into_inner().expect("premise: it looked");
            let marks = super::super::start_mark::left_in(&place.tokens);
            drop(StopsJar(socket, stop));
            let (asked, killed) = next.join().unwrap();
            assert!(!killed, "named {named}: the next one's program was ended");
            assert!(!asked, "named {named}: the next one was asked: {ended:?}");
            let unasked = marks.iter().any(|m| m.unasked);
            assert!(unasked, "named {named}: {marks:?}");
            assert!(matches!(ended, Ok(true)), "named {named}: {ended:?}");
        }
    }

    /// As above, the next jar there before the end is first asked for.
    #[test]
    fn the_end_of_a_jar_gone_before_leaves_the_next_one_alone() {
        let dir = TestDir::new("place");
        let place = place_in(dir.path(), PathBuf::from("no-jar"));
        place.prepare().unwrap();
        let socket = place.socket("tab");
        tokens::save(&place, &socket, b"last").unwrap();
        let left = LeftJar::new(socket.clone(), None, None, place.tokens.clone());
        tokens::save(&place, &socket, b"next").unwrap();
        super::super::start_mark::mark_start(&place, &socket, "tab", Vec::new())
            .unwrap()
            .keep();
        let stop = Arc::new(AtomicBool::new(false));
        let next = next_jar(UnixListener::bind(&socket).unwrap(), stop.clone());
        let ended = left.end_its_program(Duration::ZERO, || None);
        drop(StopsJar(socket, stop));
        assert_eq!(next.join().unwrap(), (false, false), "(asked, killed)");
        assert!(matches!(ended, Ok(true)), "{ended:?}");
    }
}
