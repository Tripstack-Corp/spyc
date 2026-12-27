//! Typing into a tab on a host far away (#2349): a relay between `ssh` and the
//! host's `sshd` delays what crosses it, or lets what the host says back
//! through one round trip at a time.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Mutex, PoisonError, mpsc};

use super::*;

/// How often a held relay looks whether it may go on.
const LOOK: Duration = Duration::from_millis(2);

/// What the relay does with what the host says back, piece by piece.
#[derive(Default)]
struct Back(Mutex<Held>);

#[derive(Default)]
struct Held {
    /// How many pieces the host has said.
    said: usize,
    /// Those after this one wait.
    since: Option<usize>,
    /// Whether any does.
    waits: bool,
}

impl Back {
    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hold what the host says from now on.
    fn hold(&self) {
        let mut held = self.lock();
        held.since = Some(held.said);
        held.waits = false;
    }

    /// Let back what it has said by now, and hold what it says after.
    fn let_back(&self) {
        self.hold();
    }

    fn open(&self) {
        self.lock().since = None;
    }

    /// The number of a piece just said.
    fn says(&self) -> usize {
        let mut held = self.lock();
        held.said += 1;
        held.said
    }

    fn waits(&self) -> bool {
        self.lock().waits
    }

    /// Whether the piece numbered `said` waits.
    fn holds(&self, said: usize) -> bool {
        let mut held = self.lock();
        let holds = held.since.is_some_and(|since| said > since);
        held.waits |= holds;
        drop(held);
        holds
    }
}

/// A relay to the host's `sshd`: each byte crosses `one_way` after it was
/// sent, and what comes back waits as [`Back`] says. Its threads end with
/// their connections, its listener with the test process.
struct Relay {
    port: u16,
    back: Arc<Back>,
}

impl Relay {
    fn to(port: u16, one_way: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the relay");
        let own = listener.local_addr().expect("the relay's address").port();
        let back = Arc::new(Back::default());
        let holding = Arc::clone(&back);
        std::thread::spawn(move || {
            for near in listener.incoming().map_while(Result::ok) {
                let Ok(far) = TcpStream::connect(("127.0.0.1", port)) else {
                    return;
                };
                let _ = (near.set_nodelay(true), far.set_nodelay(true));
                let ends = (near.try_clone(), far.try_clone());
                let (Ok(near_too), Ok(far_too)) = ends else {
                    return;
                };
                carry(near, far, one_way, Arc::default());
                carry(far_too, near_too, one_way, Arc::clone(&holding));
            }
        });
        Self { port: own, back }
    }

    /// The options that send `ssh` through it.
    fn note(&self, scene: &Scene) {
        scene.note_way(None, &["-o", &format!("Port={}", self.port)]);
    }
}

/// Carry what `from` says to `to`, each piece `one_way` later. A piece sleeps on
/// a thread of its own, so none waits for the one before it.
fn carry(mut from: TcpStream, mut to: TcpStream, one_way: Duration, back: Arc<Back>) {
    let (tx, rx) = mpsc::channel::<(usize, mpsc::Receiver<Vec<u8>>)>();
    let reads = Arc::clone(&back);
    std::thread::spawn(move || {
        let mut buf = vec![0; 64 * 1024];
        while let Ok(n) = from.read(&mut buf) {
            let (over, crossed) = mpsc::channel();
            if n == 0 || tx.send((reads.says(), crossed)).is_err() {
                return;
            }
            let piece = buf[..n].to_vec();
            std::thread::spawn(move || {
                std::thread::sleep(one_way);
                let _ = over.send(piece);
            });
        }
    });
    std::thread::spawn(move || {
        for (said, crossed) in rx {
            let Ok(piece) = crossed.recv() else {
                break;
            };
            while back.holds(said) {
                std::thread::sleep(LOOK);
            }
            if to.write_all(&piece).is_err() {
                break;
            }
        }
        let _ = to.shutdown(Shutdown::Both);
    });
}

const KEYS: usize = 40;

/// The pause between keys of a quick typist.
const TYPED_EVERY: Duration = Duration::from_millis(100);

/// The round trips [`KEYS`] keys may take: the keys typed while one is under
/// way go together in the next.
const TRIPS: usize = 5;

/// Keys typed faster than their host answers reach the program a few round
/// trips after the first, however many they are: the relay lets one trip's
/// answers back at a time, and counts them.
#[test]
fn typing_into_a_remote_tab_isnt_a_key_a_round_trip() {
    let Some(mut scene) = Scene::new("rt-typing") else {
        return;
    };
    // The held answers hold the keepalives' too.
    scene.keepalive = 60;
    scene.run(|scene| {
        let relay = Relay::to(scene.ssh.port(), Duration::ZERO);
        relay.note(scene);
        let mut app = scene.app_as_noted();
        let typed = scene.dir.path().join("typed");
        let command = format!(
            "tab @rt-typing stty -icanon -echo; : > {0}; exec cat > {0}",
            typed.display()
        );
        app.dispatch_command(&command);
        land(&mut app);
        let arrived = || std::fs::read_to_string(&typed).map_or(0, |s| s.len());
        eventually("the program to start", || typed.exists());
        relay.back.hold();
        for _ in 0..KEYS {
            type_into(&mut app, b"k");
        }
        eventually("the first key to arrive", || arrived() > 0);
        let mut trips = 0;
        eventually("every key to arrive", || {
            if arrived() < KEYS && trips < TRIPS && relay.back.waits() {
                relay.back.let_back();
                trips += 1;
            }
            arrived() == KEYS
        });
        relay.back.open();
        scene.close(&mut app);
    });
}

/// How long [`KEYS`] keys take to come back over an added 50 and 200 ms round
/// trip: it says as each is under way, for a reader that stamps its lines, and
/// judges nothing.
#[test]
#[ignore = "a measurement: run it alone, with --nocapture, its lines stamped"]
fn how_long_typing_takes_over_a_far_link() {
    for (name, rtt) in [("rt-50ms", 50), ("rt-200ms", 200)] {
        let Some(scene) = Scene::new(name) else {
            return;
        };
        scene.run(|scene| {
            let relay = Relay::to(scene.ssh.port(), Duration::from_millis(rtt / 2));
            relay.note(scene);
            let mut app = scene.app_as_noted();
            eprintln!("{rtt} ms: opening");
            scene.tab(&mut app);
            eprintln!("{rtt} ms: open");
            for _ in 0..KEYS {
                type_into(&mut app, b"k");
            }
            shows(&mut app, &"k".repeat(KEYS));
            eprintln!("{rtt} ms: {KEYS} keys back");
            for _ in 0..KEYS {
                type_into(&mut app, b"j");
                std::thread::sleep(TYPED_EVERY);
            }
            eprintln!("{rtt} ms: {KEYS} more typed, one each {TYPED_EVERY:?}");
            shows(&mut app, &"j".repeat(KEYS));
            eprintln!("{rtt} ms: they are back");
            scene.close(&mut app);
        });
    }
}
