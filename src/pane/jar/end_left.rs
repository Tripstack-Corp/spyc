//! Ending the program a start was to take back, or to end first, when that
//! start has gone without it: its tab closed, or spyc quits. It goes through
//! the jar the program runs in, by its socket and token, so it needs nothing
//! of the `spyc-jar` a start waits for (#1926).
//!
//! It ends only the program the start was for: a jar that is another process
//! than the record names is left alone, and so is one another spyc owns. It is
//! asked, then killed after a grace, as a landed tab's is, a shell too
//! (`pty_host::ending`).
//!
//! A silent jar is asked again for [`END_HELD_WAIT`], past the longest a
//! running one answers nothing, while spyc runs on; a spyc that leaves waits
//! no longer than for a landed tab's: the grace and [`EXIT_WAIT`]. Running
//! out is an error that says why, for the tab to be named by.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Context;
use spyc_jar::client::{Client, Refusal, met_in};
use spyc_jar::proto::{JarSignal, Msg, reason};

use super::Asks;
use super::link::EXIT_WAIT;
use super::take::{Holder, LET_GO_POLL, OwnedElsewhere, holder_at_most};
use super::{END_HELD_WAIT, JarProcess, PING_EVERY, held, place, runs, tokens};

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
}

impl LeftJar {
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
            let token = tokens::load_in(&self.tokens, &self.socket)
                .context("this spyc has no token for it")?;
            let wait = left.min(EXIT_WAIT);
            match place::connect_owner_at_most(&self.tokens, &self.socket, wait, &token) {
                Ok((client, _)) if !self.is_its(&client) => return Ok(false),
                Ok((client, welcome)) => match end_through(client, &welcome, self.asks, grace) {
                    Ok(()) => return Ok(true),
                    Err(e) if met_in(&e).is_some() => return Err(e),
                    Err(e) => last = Some(e),
                },
                Err(e) if met_in(&e).is_some() => return Err(e),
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
            self.program.is_none_or(|p| !runs(p)),
            "it has gone, and its program runs on"
        );
        Ok(true)
    }

    /// Whether the jar the record names may still hold the program.
    fn held(&self) -> bool {
        self.process.is_none_or(runs) && held(Some(&self.socket), self.process).is_some()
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
    let asks = if asks.by_front() {
        match front_of(&mut client, grace) {
            Ok(Front::Ended) => return Ok(()),
            Ok(Front::Group(group)) if group != 0 => asks.given(Some(leads(welcome, group))),
            Ok(Front::Group(_) | Front::Unsaid) => asks.given(None),
            Err(e) => {
                // As below.
                let _ = tell(&client, JarSignal::Kill);
                return Err(e);
            }
        }
    } else {
        asks.given(None)
    };
    for signal in asks {
        tell(&client, *signal)?;
    }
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
        let left = LeftJar {
            socket,
            process: None,
            program: None,
            tokens: place.tokens,
            asks: Asks::ANY,
        };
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
}
