//! A jar for tests that speaks the protocol and does nothing else. It
//! welcomes one owner, naming whatever pid the test gives as its program,
//! hands the test each frame it receives, and answers a `Kill` or a
//! `Terminate` with the program's exit, as a jar whose program died does.
//! Given a bystander's pid, it shows whether spyc asked the jar for a signal
//! or sent one to the number (SPYC-TRAP `jar-signals-through-the-jar`).

use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use spyc_jar::client::Client;
use spyc_jar::proto::{self, JarSignal, Msg, Role};

use super::{ReplayGate, Resume, connect, offsets, test_dir};
use crate::pane::pty_host::PtyHost;

/// How long one frame may take to arrive.
pub const WAIT: Duration = Duration::from_secs(5);

/// The jar's side of the one connection, and its directory.
pub struct FakeJar {
    frames: mpsc::Receiver<Msg>,
    to_owner: UnixStream,
    reading: Reading,
    /// Listening, so the jar counts as running. Dropped before the
    /// directory, whose sweep then finds no jar to end.
    _listener: UnixListener,
    _dir: test_dir::TestDir,
}

impl FakeJar {
    /// The next frame that isn't a ping.
    pub fn next(&self) -> Msg {
        let until = Instant::now() + WAIT;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.frames.recv_timeout(left) {
                Ok(Msg::Ping { .. }) => {}
                Ok(m) => return m,
                Err(e) => panic!("the jar heard nothing more: {e}"),
            }
        }
    }

    /// The jar goes, as one that was killed does: its connection closes,
    /// every end of it.
    pub fn hang_up(self) {
        let _ = self.to_owner.shutdown(std::net::Shutdown::Both);
    }

    pub fn send(&mut self, msg: &Msg) {
        proto::write_msg(&mut self.to_owner, msg).expect("the owner is connected");
    }

    /// The jar goes, its connection shut under the owner, as when the jar
    /// is killed with what the owner sent unread.
    pub fn vanish(&self) {
        let _ = self.to_owner.shutdown(std::net::Shutdown::Both);
    }

    /// Stop reading once the frame being read is in, as a jar that reads
    /// slowly: what the owner sends then waits in its socket, and past what
    /// that holds, in its outbox. [`Reading::go_on`] reads again.
    pub fn hold(&self) -> Reading {
        self.reading.set(true);
        self.reading.clone()
    }

    /// Every frame still to come, pings aside, until the connection ends:
    /// waited for under the hang guard.
    pub fn rest(&self) -> Vec<Msg> {
        let mut got = Vec::new();
        let mut patience = crate::patience::Patience::new("the fake jar's connection to end");
        loop {
            match self.frames.recv_timeout(WAIT) {
                Ok(Msg::Ping { .. }) => {}
                Ok(m) => got.push(m),
                Err(mpsc::RecvTimeoutError::Disconnected) => return got,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    patience.tick(|| format!("{} frames came", got.len()));
                }
            }
        }
    }
}

/// Whether a [`FakeJar`] reads: held, it reads nothing more.
#[derive(Clone, Default)]
pub struct Reading(Arc<(Mutex<bool>, Condvar)>);

impl Reading {
    /// Read again, and go on reading.
    pub fn go_on(&self) {
        self.set(false);
    }

    fn set(&self, held: bool) {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) = held;
        self.0.1.notify_all();
    }

    fn wait_while_held(&self) {
        let held = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        drop(
            self.0
                .1
                .wait_while(held, |h| *h)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// A host whose program runs in a fake jar that names `pid` as its program.
pub fn host_in_fake_jar(pid: u32) -> (FakeJar, PtyHost) {
    host_in_fake_jar_at(pid, 0)
}

/// [`host_in_fake_jar`], taken back from a jar whose head is `head`: the
/// bytes the test sends before it are the replay.
pub fn host_in_fake_jar_at(pid: u32, head: u64) -> (FakeJar, PtyHost) {
    let dir = test_dir::TestDir::new("jf");
    let socket = dir.path().join("fake.sock");
    let listener = UnixListener::bind(&socket).expect("bind the fake jar's socket");
    let accepting = listener.try_clone().expect("clone the listener");
    let (tx, frames) = mpsc::channel();
    let (conn_tx, conn_rx) = mpsc::channel();
    let reading = Reading::default();
    let held = reading.clone();
    std::thread::spawn(move || {
        let Ok((mut conn, _)) = accepting.accept() else {
            return;
        };
        drop(accepting);
        let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
            return;
        };
        let welcome = Msg::Welcome {
            version: proto::VERSION,
            child_pid: pid,
            head,
            base: 0,
            rows: 24,
            cols: 80,
        };
        if proto::write_msg(&mut conn, &welcome).is_err() {
            return;
        }
        let Ok(mut answer) = conn.try_clone() else {
            return;
        };
        if conn_tx
            .send(conn.try_clone().expect("clone the connection"))
            .is_err()
        {
            return;
        }
        loop {
            held.wait_while_held();
            let Ok(Some(m)) = proto::read_msg(&mut conn) else {
                break;
            };
            if let Msg::Signal { signal } = m
                && let Some(JarSignal::Kill | JarSignal::Terminate) = JarSignal::from_wire(signal)
            {
                let _ = proto::write_msg(
                    &mut answer,
                    &Msg::Exited {
                        code: 9,
                        signaled: true,
                    },
                );
            }
            if tx.send(m).is_err() {
                break;
            }
        }
    });
    let (client, welcome) =
        Client::connect(&socket, Role::Owner, WAIT, b"token").expect("the fake jar answers");
    let Msg::Welcome { child_pid, .. } = welcome else {
        panic!("no welcome: {welcome:?}");
    };
    let fresh = Resume {
        pid: child_pid,
        replay: 0,
        offsets: offsets::Offsets::new(0),
        gate: if head == 0 {
            ReplayGate::open()
        } else {
            ReplayGate::until(head)
        },
    };
    let jarred = connect(
        client,
        fresh,
        &socket,
        (24, 80),
        super::repaint::REPAINT_HOLD,
    )
    .expect("take the fake jar");
    let host = PtyHost::around_jar(jarred, (24, 80)).expect("a host around the fake jar");
    let to_owner = conn_rx
        .recv_timeout(WAIT)
        .expect("the fake jar's connection");
    let jar = FakeJar {
        frames,
        to_owner,
        reading,
        _listener: listener,
        _dir: dir,
    };
    assert_eq!(
        jar.next(),
        Msg::Replay { from: 0 },
        "premise: the owner asks for its log"
    );
    (jar, host)
}
