//! Ending the program a start was to take back, or to end first, when that
//! start has gone without it: its tab closed, or spyc quits (owner ruling
//! 93). It goes through the jar the program runs in, by its socket and token,
//! so it needs nothing of the `spyc-jar` a start waits for (#1926).
//!
//! It ends only the program the start was for: a jar that is another process
//! than the record names is left alone, and so is one another spyc owns. It is
//! asked, then killed after a grace, as a landed tab's is.
//!
//! A silent jar is asked again for [`END_HELD_WAIT`], past the longest a
//! running one answers nothing, while spyc runs on; a spyc that leaves waits
//! no longer than for a landed tab's: the grace and [`EXIT_WAIT`]. Running
//! out is an error that says why, for the tab to be named by.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Context;
use spyc_jar::client::{Client, Refusal, met_in};
use spyc_jar::proto::{JarSignal, Msg, Role, reason};

use super::link::EXIT_WAIT;
use super::take::{Holder, LET_GO_POLL, OwnedElsewhere, holder};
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
}

impl LeftJar {
    /// End its program, given `grace` once asked: whether it has ended, and
    /// not when another spyc's or another process's jar was left alone. An
    /// error when its end wasn't seen, and why. `leaving` says since when
    /// spyc has waited for it to leave.
    pub fn end(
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
            match place::connect_at_most(&self.socket, Role::Owner, wait, &token) {
                Ok((client, _)) if !self.is_its(&client) => return Ok(false),
                Ok((client, _)) => match end_through(client, grace) {
                    Ok(()) => return Ok(true),
                    Err(e) if met_in(&e).is_some() => return Err(e),
                    Err(e) => last = Some(e),
                },
                Err(e) if met_in(&e).is_some() => return Err(e),
                Err(e) => match e.downcast_ref::<Refusal>().map(|r| r.reason) {
                    Some(reason::OWNER_PRESENT) => match holder(&self.socket) {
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

/// End the program of the jar `client` owns, and see its exit.
fn end_through(mut client: Client, grace: Duration) -> anyhow::Result<()> {
    client.send(&Msg::Signal {
        signal: JarSignal::Terminate as i32,
    })?;
    // From the newest byte: only the exit matters now.
    // SPYC-TRAP(new-owner-caught-up): the ack, which the jar takes as its
    // newest byte, has it read on to that exit.
    client.send(&Msg::Replay { from: u64::MAX })?;
    client.send(&Msg::Ack { offset: u64::MAX })?;
    let mut sent = Instant::now();
    let mut kill_at = Some(sent + grace);
    let until = sent + grace + EXIT_WAIT;
    while Instant::now() < until {
        if kill_at.is_some_and(|at| Instant::now() >= at) {
            kill_at = None;
            client.send(&Msg::Signal {
                signal: JarSignal::Kill as i32,
            })?;
        }
        if sent.elapsed() >= PING_EVERY {
            client.send(&Msg::Ping { n: 0 })?;
            sent = Instant::now();
        }
        match client.recv(LET_GO_POLL)? {
            Some(Msg::Exited { .. }) => {
                // A jar already gone needs no ack.
                let _ = client.send(&Msg::AckExit);
                return Ok(());
            }
            Some(Msg::Output { offset, bytes }) => client.send(&Msg::Ack {
                offset: offset + bytes.len() as u64,
            })?,
            Some(_) | None => {}
        }
    }
    anyhow::bail!("its program was told to end, and no exit came")
}
