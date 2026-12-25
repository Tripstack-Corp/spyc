//! A link that is slow or down, for a test: a TCP relay on `127.0.0.1`
//! between `ssh` and the harness's `sshd` (`ssh_host.rs`). It is this
//! process's own threads, so it needs no root, as a delay set in the kernel
//! would.
//!
//! - **Slow** ([`Relay::set_round_trip`]): each direction holds what it
//!   reads for half the round trip, in order, so an answer comes back no
//!   sooner than the round trip after its question.
//! - **Down** ([`Relay::drop_link`]): nothing crosses, an end's close
//!   included, and neither end hears of it, as when a laptop sleeps or
//!   leaves its network. A new connection is closed at once. Back up
//!   ([`Relay::restore_link`]), what waited goes on, to an end still there.
//!
//! What it isn't: no limit on bandwidth, no lost or reordered segment, and
//! each connection has a delay of its own rather than a queue they share.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How many reads a direction holds before it reads no more: a bound on
/// what a link that is down keeps.
const HELD_READS: usize = 1024;

/// The relay, listening until it is dropped; every connection through it
/// ends then.
pub struct Relay {
    port: u16,
    link: Arc<Link>,
}

/// The link's state, and word of each change to it.
#[derive(Default)]
struct Link {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    one_way: Duration,
    down: bool,
    ended: bool,
    /// Both sockets of each connection, to end them with the relay.
    sockets: Vec<TcpStream>,
}

/// What a direction read and when; `None` is the end of what it reads.
type Heard = (Instant, Option<Vec<u8>>);

impl Relay {
    /// A relay taking connections on `listener` to `port` on `127.0.0.1`,
    /// up and with no delay.
    pub fn start(listener: TcpListener, port: u16) -> Self {
        let link = Arc::new(Link::default());
        let own = listener.local_addr().expect("the relay's address").port();
        {
            let link = Arc::clone(&link);
            std::thread::spawn(move || link.accept(&listener, port));
        }
        Self { port: own, link }
    }

    /// Hold what crosses the link so an answer takes `round_trip` at the
    /// least, half of it each way; what is crossing now too.
    pub fn set_round_trip(&self, round_trip: Duration) {
        self.link.change(|state| state.one_way = round_trip / 2);
    }

    /// Fault point: the link goes down until [`Self::restore_link`].
    pub fn drop_link(&self) {
        self.link.change(|state| state.down = true);
    }

    /// The link is up again.
    pub fn restore_link(&self) {
        self.link.change(|state| state.down = false);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.link.change(|state| {
            state.ended = true;
            for socket in state.sockets.drain(..) {
                let _ = socket.shutdown(Shutdown::Both);
            }
        });
        // The accepting thread hears of it by a connection.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

impl Link {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state());
        self.changed.notify_all();
    }

    fn accept(self: &Arc<Self>, listener: &TcpListener, port: u16) {
        for near in listener.incoming().map_while(Result::ok) {
            let mut state = self.state();
            if state.ended {
                return;
            }
            // Shut down, not only closed: a child forked meanwhile may hold
            // a copy of the socket.
            if state.down {
                let _ = near.shutdown(Shutdown::Both);
                continue;
            }
            let Ok(far) = TcpStream::connect(("127.0.0.1", port)) else {
                let _ = near.shutdown(Shutdown::Both);
                continue;
            };
            for socket in [&near, &far] {
                let _ = socket.set_nodelay(true);
                state.sockets.push(copy_of(socket));
            }
            drop(state);
            self.carry(copy_of(&near), copy_of(&far));
            self.carry(far, near);
        }
    }

    /// Carry what `from` says to `to`, on two threads: one reads, so each
    /// read has its own time, and one writes when the link lets it.
    fn carry(self: &Arc<Self>, from: TcpStream, to: TcpStream) {
        let (heard, due) = sync_channel(HELD_READS);
        std::thread::spawn(move || read(from, &heard));
        let link = Arc::clone(self);
        std::thread::spawn(move || link.write(&due, to));
    }

    fn write(&self, due: &Receiver<Heard>, mut to: TcpStream) {
        for (read_at, bytes) in due {
            if !self.crosses(read_at) {
                return;
            }
            let Some(bytes) = bytes else {
                let _ = to.shutdown(Shutdown::Write);
                return;
            };
            if to.write_all(&bytes).is_err() {
                return;
            }
        }
    }

    /// Wait until what was read at `read_at` has crossed the link; false
    /// when the relay ends first.
    fn crosses(&self, read_at: Instant) -> bool {
        let mut state = self.state();
        loop {
            if state.ended {
                return false;
            }
            let left = state.one_way.saturating_sub(read_at.elapsed());
            state = if state.down {
                self.changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner)
            } else if left.is_zero() {
                return true;
            } else {
                self.changed
                    .wait_timeout(state, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            };
        }
    }
}

/// Read `from` to its end into `heard`; an error is an end.
fn read(mut from: TcpStream, heard: &SyncSender<Heard>) {
    let mut buf = vec![0u8; 16384];
    loop {
        let n = match from.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => 0,
        };
        let bytes = (n > 0).then(|| buf[..n].to_vec());
        if heard.send((Instant::now(), bytes)).is_err() || n == 0 {
            return;
        }
    }
}

fn copy_of(socket: &TcpStream) -> TcpStream {
    socket.try_clone().expect("a copy of the relay's socket")
}
