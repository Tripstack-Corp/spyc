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

/// How slow a relay's link is, each way: how long after it went a byte comes, and
/// how long the line is taken by each.
#[derive(Default)]
struct Slow(Mutex<(Duration, Duration)>);

impl Slow {
    fn set(&self, one_way: Duration, a_byte: Duration) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = (one_way, a_byte);
    }

    fn get(&self) -> (Duration, Duration) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A relay to the host's `sshd`: what is said crosses as [`Slow`] has it, and what
/// comes back waits as [`Back`] says. Its threads end with their connections, its
/// listener with the test process.
struct Relay {
    port: u16,
    back: Arc<Back>,
    slow: Arc<Slow>,
}

impl Relay {
    fn to(port: u16, one_way: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the relay");
        let own = listener.local_addr().expect("the relay's address").port();
        let back = Arc::new(Back::default());
        let holding = Arc::clone(&back);
        let slow = Arc::new(Slow::default());
        slow.set(one_way, Duration::ZERO);
        let slowly = Arc::clone(&slow);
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
                carry(near, far, Arc::clone(&slowly), Arc::default());
                carry(far_too, near_too, Arc::clone(&slowly), Arc::clone(&holding));
            }
        });
        Self {
            port: own,
            back,
            slow,
        }
    }

    /// The options that send `ssh` through it.
    fn note(&self, scene: &Scene) {
        scene.note_way(None, &["-o", &format!("Port={}", self.port)]);
    }
}

/// Carry what `from` says to `to`, each piece as late as `slow` has it. A piece sleeps
/// on a thread of its own, so none waits for the one before it but for the line.
fn carry(mut from: TcpStream, mut to: TcpStream, slow: Arc<Slow>, back: Arc<Back>) {
    let (tx, rx) = mpsc::channel::<(usize, mpsc::Receiver<Vec<u8>>)>();
    let reads = Arc::clone(&back);
    std::thread::spawn(move || {
        let mut buf = vec![0; 64 * 1024];
        loop {
            let (one_way, a_byte) = slow.get();
            let most = if a_byte.is_zero() { buf.len() } else { 4096 };
            let Ok(n) = from.read(&mut buf[..most]) else {
                return;
            };
            std::thread::sleep(a_byte * n as u32);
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

/// What else the link carries meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beside {
    Nothing,
    /// `spyc` on its way there, as it follows its jar.
    TheCopy,
    /// The same bytes sent with no pace.
    AsFastAsItGoes,
}

/// How long a key waits for its echo over a link of 100 ms and 1 MB a second, with
/// `spyc` on its way there and without (#2874): it says as each key goes and as it is
/// back, for a reader that stamps its lines, and judges nothing.
#[test]
#[ignore = "a measurement: run it alone, with --nocapture, its lines stamped"]
fn how_long_an_echo_takes_beside_the_copy() {
    for (name, beside) in [
        ("rt-echo-alone", Beside::Nothing),
        ("rt-echo-copy", Beside::TheCopy),
        ("rt-echo-fast", Beside::AsFastAsItGoes),
    ] {
        let Some(scene) = Scene::new(name) else {
            return;
        };
        scene.run(|scene| {
            let relay = Relay::to(scene.ssh.port(), Duration::ZERO);
            relay.note(scene);
            let mut app = scene.app_as_noted();
            scene.tab(&mut app);
            let hosts = crate::remote::ssh::hosts();
            if beside != Beside::TheCopy {
                hosts.wait_for_spyc(name).expect("spyc there");
            }
            relay
                .slow
                .set(Duration::from_millis(50), Duration::from_micros(1));
            let (link, ready) = hosts.connected(name).expect("connected");
            let part = Path::new(&ready.entry).join(".spyc.part");
            let sent = || part.metadata().map_or(0, |m| m.len());
            let mut fast = (beside == Beside::AsFastAsItGoes).then(|| {
                let spyc = std::fs::File::open(built_jar().with_file_name("spyc")).unwrap();
                let mut command = link.far_command();
                command.arg("cat > /dev/null").stdin(spyc);
                command.fork_spawn().expect("send it")
            });
            // The pace settles: the link is another one now.
            std::thread::sleep(Duration::from_secs(25));
            let keys = |app: &mut App| shown(app).matches('~').count();
            let before = keys(&mut app);
            for nth in 1..=60 {
                eprintln!("{beside:?} typed, {} bytes there", sent());
                type_into(&mut app, b"~");
                crate::patience::until("the echo", Duration::from_millis(1), || {
                    keys(&mut app) == before + nth
                });
                eprintln!("{beside:?} back");
                std::thread::sleep(TYPED_EVERY);
            }
            assert_eq!(hosts.spyc_follows_for_sure(name), beside == Beside::TheCopy);
            relay.slow.set(Duration::ZERO, Duration::ZERO);
            if let Some(fast) = &mut fast {
                let _ = fast.kill();
                let _ = fast.wait();
            }
            scene.close(&mut app);
        });
    }
}
