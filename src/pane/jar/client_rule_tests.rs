//! The client rule (SPYC-TRAP `jar-client-rule`): a client that meets a
//! critical kind it doesn't know closes its connection, says which kind, and
//! doesn't connect again on its own or on a timer.
//!
//! The guard keeps it in one place. Every client reads through
//! `Client::recv`, which hands such a kind to `client/rule.rs`, and only
//! there is the connection closed and the kind named; no caller handles the
//! decoder's word for it itself, and each holder of a connection reads the
//! rule's verdict. Fails closed: it must read spyc's and the jar crate's
//! sources, and find the rule where it lives.

use std::path::Path;
use std::time::Duration;

/// Where a client meets a critical kind it doesn't know: `Client::recv`.
const RECV: &str = "crates/spyc-jar/src/client.rs";

/// The rule itself: it closes the connection and names the kind.
const RULE: &str = "crates/spyc-jar/src/client/rule.rs";

/// What holds a connection to a jar, and keeps the fact: the tab's owner
/// link and its take-back, the MCP proxy, and the attach client.
const HOLDERS: [&str; 4] = [
    "src/pane/jar/link.rs",
    "src/pane/jar/take.rs",
    "src/mcp/follow.rs",
    "crates/spyc-jar/src/attach.rs",
];

/// Where such a kind is the jar's business, not a client's: the decoder that
/// names it, and the jar's own connections, live and held, which answer
/// `unsupported` and keep the connection.
const JAR_SIDE: [&str; 3] = [
    "crates/spyc-jar/src/proto.rs",
    "crates/spyc-jar/src/jar/",
    "crates/spyc-jar/src/held.rs",
];

/// The decoder's word for a critical kind this side doesn't know.
const UNKNOWN: &str = "UnknownCritical";

/// A kind no version-1 jar sends, in the range kept for kinds no release
/// knows.
const LATER_KIND: u8 = 250;

#[test]
fn every_client_meets_an_unknown_critical_kind_through_the_one_rule() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources: Vec<(String, String)> = crate::size_guard::rust_sources(repo)
        .into_iter()
        .filter(|(p, _)| p.starts_with("src/") || p.starts_with("crates/spyc-jar/src/"))
        .filter(|(p, _)| !crate::size_guard::is_test_module(p))
        .collect();
    let clients = sources
        .iter()
        .filter(|(p, _)| p.starts_with("src/pane/jar/") || p.starts_with("src/mcp/"))
        .count();
    assert!(
        sources.len() > 300 && clients > 20,
        "read {} files, {clients} of them spyc's jar and MCP clients: the guard would check \
         nothing",
        sources.len()
    );
    let production = |path: &str| {
        sources.iter().find(|(p, _)| p == path).map_or_else(
            || panic!("{path} is missing: point the guard at the client rule"),
            |(_, src)| crate::guard_support::production_half(src),
        )
    };
    let recv = production(RECV);
    assert_eq!(
        recv.matches(UNKNOWN).count(),
        1,
        "{RECV}: Client::recv must meet a critical kind the client doesn't know in one place"
    );
    assert!(
        recv.contains("rule::closed("),
        "{RECV}: Client::recv must hand that kind to the client rule, which closes the \
         connection and names it"
    );
    assert!(
        production(RULE).contains(".shutdown("),
        "{RULE}: the client rule must close the connection, every half of it"
    );
    for holder in HOLDERS {
        assert!(
            production(holder).contains("met_in("),
            "{holder} holds a connection to a jar but never reads the client rule's verdict"
        );
    }
    let offenders: Vec<&str> = sources
        .iter()
        .filter(|(p, _)| p != RECV && !JAR_SIDE.iter().any(|j| p.starts_with(j)))
        .filter(|(_, src)| crate::guard_support::production_half(src).contains(UNKNOWN))
        .map(|(p, _)| p.as_str())
        .collect();
    assert!(
        offenders.is_empty(),
        "these handle a critical kind they don't know themselves; leave it to the client rule \
         in {RULE}: {offenders:?}"
    );
    let namers: Vec<&str> = sources
        .iter()
        .filter(|(p, _)| p != RULE)
        .filter(|(_, src)| crate::guard_support::production_half(src).contains("UnknownKind {"))
        .map(|(p, _)| p.as_str())
        .collect();
    assert!(
        namers.is_empty(),
        "these name an unknown critical kind themselves; only the client rule in {RULE} does: \
         {namers:?}"
    );
}

/// A frame as a later side would build it.
fn frame(kind: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
    let len = u32::try_from(payload.len() + 2).expect("a small frame");
    let mut f = len.to_be_bytes().to_vec();
    f.extend([kind, flags]);
    f.extend(payload);
    f
}

/// What a later version appends to a fixed payload.
const LATER: &[u8] = b"\x00\x03\x01later-field";

/// `msg` with what a later version might add after its last field.
fn grown(msg: &spyc_jar::proto::Msg) -> Vec<u8> {
    let mut f = spyc_jar::proto::encode(msg);
    f.extend(LATER);
    let len = u32::try_from(f.len() - 4).expect("a small frame");
    f[..4].copy_from_slice(&len.to_be_bytes());
    f
}

/// A later jar's `welcome`: an ancillary frame of a kind version 1 doesn't
/// know before it and after it, and its payload grown at its end.
fn later_welcome(conn: &mut std::os::unix::net::UnixStream, pid: u32) {
    use std::io::Write as _;
    conn.write_all(&frame(LATER_KIND, 0, b"before the welcome"))
        .expect("an ancillary frame");
    conn.write_all(&grown(&spyc_jar::proto::Msg::Welcome {
        version: 1,
        child_pid: pid,
        head: 0,
        base: 0,
        rows: 24,
        cols: 80,
    }))
    .expect("the welcome");
    conn.write_all(&frame(LATER_KIND, 0, b"after the welcome"))
        .expect("an ancillary frame");
}

/// What a [`LinkedJar`] heard from its owner.
enum Heard {
    Frame(spyc_jar::proto::Msg),
    Ended,
}

/// The later jar's side of the owner's connection, from [`host_in_later_jar`].
struct LinkedJar {
    to_owner: std::os::unix::net::UnixStream,
    heard: std::sync::mpsc::Receiver<Heard>,
    _listener: std::os::unix::net::UnixListener,
    _dir: super::test_dir::TestDir,
}

impl LinkedJar {
    fn send(&mut self, bytes: &[u8]) {
        use std::io::Write as _;
        self.to_owner
            .write_all(bytes)
            .expect("the owner is connected");
    }

    fn send_msg(&mut self, msg: &spyc_jar::proto::Msg) {
        self.send(&spyc_jar::proto::encode(msg));
    }

    fn until(&self, what: &str, want: impl Fn(&spyc_jar::proto::Msg) -> bool) {
        let mut patience = crate::patience::Patience::new(what);
        loop {
            patience.tick(String::new);
            match self.heard.recv_timeout(super::fake::WAIT) {
                Ok(Heard::Frame(m)) if want(&m) => return,
                Ok(Heard::Frame(_)) | Err(_) => {}
                Ok(Heard::Ended) => panic!("the owner's connection ended waiting for {what}"),
            }
        }
    }

    /// Whether the owner has ended its connection, without waiting.
    fn ended(&self) -> bool {
        while let Ok(h) = self.heard.try_recv() {
            if matches!(h, Heard::Ended) {
                return true;
            }
        }
        false
    }
}

/// A host whose program runs in a later jar, faked, taken as spyc takes a
/// jar it starts. The fake accepts one connection and ends with it.
fn host_in_later_jar() -> (LinkedJar, crate::pane::pty_host::PtyHost) {
    use spyc_jar::proto::{self, Msg, Role};
    use std::os::unix::net::UnixListener;
    let dir = super::test_dir::TestDir::new("jg");
    let socket = dir.path().join("later.sock");
    let listener = UnixListener::bind(&socket).expect("bind the fake jar's socket");
    let accepting = listener.try_clone().expect("clone the listener");
    let (tx, heard) = std::sync::mpsc::channel();
    let (conn_tx, conn_rx) = std::sync::mpsc::channel();
    let pid = std::process::id();
    std::thread::spawn(move || {
        let Ok((mut conn, _)) = accepting.accept() else {
            return;
        };
        drop(accepting);
        let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
            return;
        };
        later_welcome(&mut conn, pid);
        if conn_tx
            .send(conn.try_clone().expect("clone the connection"))
            .is_err()
        {
            return;
        }
        loop {
            match proto::read_msg(&mut conn) {
                Ok(Some(m)) => {
                    if tx.send(Heard::Frame(m)).is_err() {
                        return;
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    let _ = tx.send(Heard::Ended);
                    return;
                }
            }
        }
    });
    let (client, welcome) =
        spyc_jar::client::Client::connect(&socket, Role::Owner, super::fake::WAIT, b"token")
            .expect("the fake jar answers");
    let Msg::Welcome { child_pid, .. } = welcome else {
        panic!("no welcome: {welcome:?}");
    };
    let fresh = super::Resume {
        pid: child_pid,
        replay: 0,
        offsets: super::offsets::Offsets::new(0),
        gate: super::ReplayGate::open(),
    };
    let jarred = super::connect(
        client,
        fresh,
        &socket,
        (24, 80),
        super::repaint::REPAINT_HOLD,
    )
    .expect("take the fake jar");
    let host = crate::pane::pty_host::PtyHost::around_jar(jarred, (24, 80))
        .expect("a host around the fake jar");
    let to_owner = conn_rx.recv().expect("the fake jar's connection");
    let jar = LinkedJar {
        to_owner,
        heard,
        _listener: listener,
        _dir: dir,
    };
    jar.until("the owner's replay", |m| matches!(m, Msg::Replay { .. }));
    (jar, host)
}

/// Drain `host` into `shown` until `done` holds of it.
fn drain_until(
    host: &mut crate::pane::pty_host::PtyHost,
    shown: &mut Vec<u8>,
    what: &str,
    done: impl Fn(&[u8]) -> bool,
) {
    let mut patience = crate::patience::Patience::new(what);
    loop {
        host.drain(|b| shown.extend_from_slice(b));
        if done(shown) {
            return;
        }
        patience.tick(|| format!("shown {:?}", String::from_utf8_lossy(shown)));
        std::thread::sleep(LOOK_AGAIN);
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// A critical kind the owner link doesn't know, from a later jar. Version
/// 1 says only what a jar does with one; under the client rule the link
/// closes its connection, so the jar's lease goes as at any close, says
/// which kind it met, and never keeps a connection it has stopped reading:
/// the jar would keep the lease for an owner that takes nothing, its writer
/// waiting on it, while the tab says it is detached and a take-back is
/// refused for the owner the jar still has. Nothing after the kind is acted
/// on. The tab stays `[detached]`, its screen naming the kind in the owner's
/// words, its program running on in the jar, and its lease isn't taken for
/// lapsed, so nothing takes it back on its own or on a timer (#1790).
#[test]
fn the_owner_link_meeting_an_unknown_critical_kind_lets_go_and_stays_detached_naming_it() {
    use spyc_jar::proto::{CRITICAL, Msg};
    let (mut jar, mut host) = host_in_later_jar();
    jar.send_msg(&Msg::Output {
        offset: 0,
        bytes: b"before|".to_vec(),
    });
    let mut shown = Vec::new();
    drain_until(&mut host, &mut shown, "the output before", |s| {
        contains(s, b"before|")
    });
    // One write, so the link can't have closed between the two frames.
    jar.send(
        &[
            frame(LATER_KIND, CRITICAL, b"a later order"),
            spyc_jar::proto::encode(&Msg::Output {
                offset: 7,
                bytes: b"after|".to_vec(),
            }),
        ]
        .concat(),
    );
    let mut patience = crate::patience::Patience::new("the tab to close");
    while !host.drain(|b| shown.extend_from_slice(b)).newly_closed {
        patience.tick(|| format!("shown {:?}", String::from_utf8_lossy(&shown)));
        std::thread::sleep(LOOK_AGAIN);
    }
    let shown = String::from_utf8_lossy(&shown);
    assert!(
        shown.contains(&met_screen(LATER_KIND)),
        "the tab's screen isn't the ruled one: {shown:?}"
    );
    assert!(
        !shown.contains("after|"),
        "the owner link carried on past the critical kind: {shown:?}"
    );
    let status = host.child.try_wait().expect("the tab's exit");
    assert_eq!(
        status.as_ref().and_then(portable_pty::ExitStatus::signal),
        Some(super::Lost::Held.label()),
        "the tab reads other than [detached]"
    );
    assert!(
        host.lapsed_lease().is_none(),
        "the tab's lease was taken for lapsed, to be taken back on its own"
    );
    let mut patience = crate::patience::Patience::new("the owner link to let its connection go");
    while !jar.ended() {
        patience.tick(|| "the link kept its connection, reading nothing".to_string());
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// The screen of a tab whose jar sent the critical `kind`, as the owner
/// ruled it word for word.
fn met_screen(kind: u8) -> String {
    format!(
        "[spyc: this tab's jar sent a message this spyc doesn't know (kind {kind}), so the tab \
         let go of it. Its program runs on in the jar. A newer spyc can take it back: :upgrade. \
         ^a R ends the program and starts it again; ^a x closes the tab and leaves the program \
         running.]"
    )
}

/// The repaint hold of a [`place_in`] place, whose jars these tests never
/// start: data for the place, never waited on.
const REPAINT_HOLD: Duration = Duration::from_secs(2);

/// The pause between a test's looks at what it waits for: a poll's pace,
/// which decides nothing (`crate::patience` bounds the wait).
const LOOK_AGAIN: Duration = Duration::from_millis(5);

/// A place in `dir` whose jars these tests never start.
fn place_in(dir: &Path) -> super::place::Place {
    super::place::Place {
        binary: std::path::PathBuf::from("/nonexistent"),
        dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
        tokens: dir.join("tokens"),
        hold: super::place::HOLD,
        repaint_hold: REPAINT_HOLD,
    }
}

/// Where a later jar sends a kind this spyc doesn't know.
#[derive(Clone, Copy)]
enum Later {
    /// It welcomes its owner, and sends it once asked to end its program.
    WhenEnding,
    /// It refuses each owner as taken, names this spyc as its owner to the
    /// first lookup, and sends it to each lookup after.
    AfterOneLookup,
    /// It sends it to every lookup.
    EveryLookup,
    /// It welcomes its owner, and sends it once asked for its snapshots.
    AtSnapshot,
}

/// A jar of a later version, with no lock file, so a look at it asks
/// whether it answers on a connection that sends nothing. It counts the
/// owners' hellos, the lookups and the signals it was asked for.
struct LaterJar {
    socket: std::path::PathBuf,
    owners: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    lookups: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    signals: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LaterJar {
    fn at(socket: &Path, later: Later) -> Self {
        use spyc_jar::proto::{self, Msg, Role};
        use std::sync::atomic::Ordering::SeqCst;
        use std::sync::{Arc, atomic::AtomicBool, atomic::AtomicUsize};
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        let counts = [(); 3].map(|()| Arc::new(AtomicUsize::new(0)));
        let stop = Arc::new(AtomicBool::new(false));
        let ([owners, lookups, signals], stopped) = (counts.clone(), stop.clone());
        let welcome = || Msg::Welcome {
            version: proto::VERSION,
            child_pid: 0,
            head: 0,
            base: 0,
            rows: 24,
            cols: 80,
        };
        // The later kind, then the connection read to its end: the client's
        // close.
        let meet = |conn: &mut std::os::unix::net::UnixStream| {
            use std::io::Write as _;
            let _ = conn.write_all(&[0, 0, 0, 2, LATER_KIND, proto::CRITICAL]);
            while let Ok(Some(_)) = proto::read_msg(conn) {}
        };
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stopped.load(SeqCst) {
                    break;
                }
                let Ok(mut conn) = conn else { continue };
                let _ = conn.set_read_timeout(Some(super::fake::WAIT));
                let Ok(Some(Msg::Hello { role, .. })) = proto::read_msg(&mut conn) else {
                    continue;
                };
                if role == Role::Owner {
                    owners.fetch_add(1, SeqCst);
                    if matches!(later, Later::AfterOneLookup) {
                        let refused = Msg::Refused {
                            reason: proto::reason::OWNER_PRESENT,
                            why: "the jar already has an owner".into(),
                        };
                        let _ = proto::write_msg(&mut conn, &refused);
                        continue;
                    }
                    if proto::write_msg(&mut conn, &welcome()).is_err() {
                        continue;
                    }
                    while let Ok(Some(msg)) = proto::read_msg(&mut conn) {
                        if matches!(later, Later::AtSnapshot) && matches!(msg, Msg::FetchSnapshot) {
                            meet(&mut conn);
                            break;
                        }
                        if matches!(msg, Msg::Signal { .. }) {
                            signals.fetch_add(1, SeqCst);
                            meet(&mut conn);
                            break;
                        }
                    }
                    continue;
                }
                if proto::write_msg(&mut conn, &welcome()).is_err()
                    || !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe)))
                {
                    continue;
                }
                if lookups.fetch_add(1, SeqCst) == 0 && !matches!(later, Later::EveryLookup) {
                    let fields = vec![
                        ("owner".into(), "connected".into()),
                        ("owner_pid".into(), std::process::id().to_string()),
                    ];
                    let _ = proto::write_msg(&mut conn, &Msg::Description { fields });
                } else {
                    meet(&mut conn);
                }
            }
        });
        let [owners, lookups, signals] = counts;
        Self {
            socket: socket.to_path_buf(),
            owners,
            lookups,
            signals,
            stop,
            thread: Some(thread),
        }
    }

    fn count(of: &std::sync::atomic::AtomicUsize) -> usize {
        of.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for LaterJar {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// #1790, `^a R` on a tab whose jar sent a kind spyc doesn't know: the
/// restart ends the program through the jar first, on an owner connection of
/// its own. A jar that sends the kind again during that end is met under the
/// rule: the restart refuses, naming the kind, after one try, and starts
/// nothing, since nobody saw the program end (never two of it). The jar runs
/// on.
#[test]
fn a_restart_whose_jar_sends_an_unknown_critical_kind_as_it_ends_starts_nothing() {
    let dir = super::test_dir::TestDir::new("jk");
    let place = place_in(dir.path());
    place.prepare().unwrap();
    let socket = place.socket("kkkk");
    super::tokens::save(&place, &socket, b"t").unwrap();
    let jar = LaterJar::at(&socket, Later::WhenEnding);
    let ended = super::end_held(&place, &socket, None, None, None);
    let refused = format!(
        "{:#}",
        ended.expect_err("the restart went on past a kind it doesn't know")
    );
    assert_eq!(
        LaterJar::count(&jar.signals),
        1,
        "premise: the restart asked the jar to end its program: {refused}"
    );
    assert!(
        refused.contains(&format!(
            "this tab's jar sent a message this spyc doesn't know (kind {LATER_KIND})"
        )) && refused.contains("nothing was started"),
        "the restart's refusal doesn't say so: {refused}"
    );
    assert_eq!(
        LaterJar::count(&jar.owners),
        1,
        "the restart connected again after the rule closed its connection"
    );
    assert!(
        super::held(Some(&socket), None).is_some(),
        "premise: the jar runs on"
    );
}

/// #1797: a take-back whose jar sends a kind spyc doesn't know to a lookup
/// of who owns it stops on that first meeting: the tab stays detached, its
/// screen naming the kind, and the jar is asked nothing more (one owner's
/// hello, two lookups), where the lookup loop asked it again for as long as
/// it ran.
#[test]
fn a_take_back_stops_at_the_first_lookup_that_meets_an_unknown_critical_kind() {
    use std::io::Read as _;
    let dir = super::test_dir::TestDir::new("jk");
    let place = place_in(dir.path());
    place.prepare().unwrap();
    let socket = place.socket("llll");
    super::tokens::save(&place, &socket, b"t").unwrap();
    let jar = LaterJar::at(&socket, Later::AfterOneLookup);
    let (stand_in, watch) = super::starting_watched("", None, (24, 80));
    let spec = super::Spec {
        place,
        name: "llll".into(),
        adopt: Some(socket.clone()),
        adopt_process: None,
        retake: true,
        only_back: false,
        after_quit: None,
        replay_from: None,
        exit_linger: None,
        watch: Some(watch),
        info: Vec::new(),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let asked = socket;
    let back = std::thread::spawn(move || {
        let back = super::take::back(&spec, &asked, (24, 80)).map(super::take::Back::jarred);
        let _ = tx.send(back.map_err(|e| format!("{e:#}")));
    });
    // Decided by what happens: the take-back's answer, or a third lookup.
    let mut patience = crate::patience::Patience::new("the take-back to answer or ask again");
    let answer = loop {
        if let Ok(answer) = rx.try_recv() {
            break Some(answer);
        }
        if LaterJar::count(&jar.lookups) > 2 {
            break None;
        }
        patience.tick(|| format!("{} lookups", LaterJar::count(&jar.lookups)));
        std::thread::sleep(LOOK_AGAIN);
    };
    // A take-back still asking ends with its tab.
    drop(stand_in);
    back.join().expect("the take-back ends with its tab");
    let jarred = answer
        .unwrap_or_else(|| {
            panic!(
                "the take-back asked the jar again after it met the kind: {} lookups, {} owners' \
                 hellos",
                LaterJar::count(&jar.lookups),
                LaterJar::count(&jar.owners)
            )
        })
        .expect("a take-back")
        .expect("premise: the jar runs");
    assert!(jarred.signals.is_none(), "the tab was taken back");
    let mut screen = String::new();
    jarred
        .master
        .try_clone_reader()
        .unwrap()
        .read_to_string(&mut screen)
        .unwrap();
    assert!(screen.contains(&met_screen(LATER_KIND)), "{screen:?}");
    assert_eq!(
        (LaterJar::count(&jar.owners), LaterJar::count(&jar.lookups)),
        (1, 2),
        "the take-back asked the jar again after it met the kind"
    );
}

/// #1793, the refuter's note 1: a take-back whose jar welcomes it and then
/// sends a kind spyc doesn't know ends with its tab detached, the jar no
/// spyc's. It leaves no mark naming this spyc as the jar's taker: such a mark
/// would hide the jar from every other spyc's look for as long as this one
/// runs, and no save of this spyc's would ever list the jar to take it.
#[test]
fn a_take_back_that_meets_an_unknown_kind_leaves_its_jar_unmarked() {
    let dir = super::test_dir::TestDir::new("jk");
    let place = place_in(dir.path());
    place.prepare().unwrap();
    let tokens = place.tokens.clone();
    let socket = place.socket("mmmm");
    super::tokens::save(&place, &socket, b"t").unwrap();
    let jar = LaterJar::at(&socket, Later::AtSnapshot);
    let spec = super::Spec {
        place,
        name: "mmmm".into(),
        adopt: Some(socket.clone()),
        adopt_process: None,
        retake: true,
        only_back: false,
        after_quit: None,
        replay_from: None,
        exit_linger: None,
        watch: None,
        info: Vec::new(),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let asked = socket;
    std::thread::spawn(move || {
        let back = super::take::back(&spec, &asked, (24, 80)).map(super::take::Back::jarred);
        let _ = tx.send(back.map_err(|e| format!("{e:#}")));
    });
    let mut patience = crate::patience::Patience::new("the take-back to answer");
    let answer = loop {
        if let Ok(answer) = rx.try_recv() {
            break answer;
        }
        patience.tick(|| format!("{} owners' hellos", LaterJar::count(&jar.owners)));
        std::thread::sleep(LOOK_AGAIN);
    };
    let jarred = answer.expect("a take-back").expect("premise: the jar runs");
    assert!(jarred.signals.is_none(), "the tab was taken back");
    assert_eq!(
        LaterJar::count(&jar.owners),
        1,
        "premise: the jar welcomed the take-back once"
    );
    let marks: Vec<String> = std::fs::read_dir(&tokens)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".starting"))
        .collect();
    assert!(
        marks.is_empty(),
        "a take-back that let the jar go left it marked as this spyc's: {marks:?}"
    );
}

/// #1790: a task's jar, or a capture's, that sent a kind spyc doesn't know
/// is a jar no spyc owns once the client rule has closed the connection
/// (the task or capture ended `[detached]`): the next spyc's look offers it
/// back, as the task or capture it was. That spyc holds only what it
/// restored, and a save records no task or capture that ended
/// (`saved_tasks`), so nothing of the next spyc's holds the jar.
#[test]
fn a_task_or_captures_jar_that_met_an_unknown_kind_is_offered_at_the_next_start() {
    use super::fake::{MetJar, host_met_by};
    for is in ["task", "capture"] {
        let dir = super::test_dir::TestDir::new("jko");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("oooo");
        super::tokens::save(&place, &socket, b"t").unwrap();
        let jar = MetJar::at(&socket, is);
        let host = host_met_by(&jar);
        let found = super::orphans::find(Some(place));
        drop(host);
        let offered: Vec<(&Path, &str)> = found
            .iter()
            .map(|o| (o.socket.as_path(), o.is.as_str()))
            .collect();
        assert_eq!(offered, vec![(socket.as_path(), is)], "{is}: {found:?}");
    }
}

/// The lock of the jar at `socket`, held by a process of its own as a live
/// jar holds it: an `fcntl` lock this process took would read as free here.
pub(super) struct HeldLock(std::process::Child);

impl HeldLock {
    pub(super) fn of(socket: &Path) -> Self {
        use crate::fork_lock::Fork as _;
        use std::io::BufRead as _;
        let mut holder = std::process::Command::new("python3")
            .args([
                "-I",
                "-c",
                "import fcntl, sys\nf = open(sys.argv[1], 'w')\nfcntl.lockf(f, fcntl.LOCK_EX)\n\
                 print('held', flush=True)\nsys.stdin.read()",
            ])
            .arg(spyc_jar::lock::path(socket))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .fork_spawn()
            .expect("a process to hold the jar's lock");
        let mut said = String::new();
        std::io::BufReader::new(holder.stdout.take().expect("the holder's output"))
            .read_line(&mut said)
            .expect("the holder says it holds the lock");
        assert_eq!(said.trim(), "held", "premise: the jar's lock is held");
        Self(holder)
    }
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// #1790, the owner link's look at its jar once its connection has ended: a
/// jar that holds its lock and sends a kind spyc doesn't know to each lookup
/// answered, so it runs, and isn't looked up again until a deadline.
#[test]
fn the_look_after_a_connection_ends_stops_at_a_lookup_that_meets_an_unknown_critical_kind() {
    let dir = super::test_dir::TestDir::new("jk");
    let place = place_in(dir.path());
    place.prepare().unwrap();
    let socket = place.socket("mmmm");
    let jar = LaterJar::at(&socket, Later::EveryLookup);
    let lock = HeldLock::of(&socket);
    let (tx, rx) = std::sync::mpsc::channel();
    let looked = socket;
    let look = std::thread::spawn(move || {
        let _ = tx.send(super::place::state_after_end(&looked));
    });
    // Decided by what happens: the look's answer, or a third lookup.
    let mut patience = crate::patience::Patience::new("the look to answer or ask again");
    let answer = loop {
        if let Ok(answer) = rx.try_recv() {
            break Some(answer);
        }
        if LaterJar::count(&jar.lookups) > 2 {
            break None;
        }
        patience.tick(|| format!("{} lookups", LaterJar::count(&jar.lookups)));
        std::thread::sleep(LOOK_AGAIN);
    };
    let lookups = LaterJar::count(&jar.lookups);
    // A look still asking ends once the lock is free.
    drop(lock);
    look.join()
        .expect("the look ends once the jar's lock is free");
    assert_eq!(
        answer,
        Some(super::place::SocketState::Live),
        "the jar was looked up again after it sent the kind, or read as other than running: \
         {lookups} lookups"
    );
}

/// #1790, a tab's start looking at its last jar: a jar that sends a kind
/// spyc doesn't know to each lookup stops the start at the first, which
/// refuses naming the kind, where it asked again until it couldn't tell
/// whether the jar still ran.
#[test]
fn a_start_whose_last_jar_sends_an_unknown_critical_kind_stops_naming_it() {
    let dir = super::test_dir::TestDir::new("jk");
    let place = place_in(dir.path());
    place.prepare().unwrap();
    let socket = place.socket("nnnn");
    let jar = LaterJar::at(&socket, Later::EveryLookup);
    let (tx, rx) = std::sync::mpsc::channel();
    let at = socket;
    let start = std::thread::spawn(move || {
        let cleared = super::ending::clear_for_start(&place, &at, None, || Ok(()));
        let _ = tx.send(cleared.map_err(|e| format!("{e:#}")));
    });
    // Decided by what happens: the start's answer, or a third lookup.
    let mut patience = crate::patience::Patience::new("the start to answer or ask again");
    let answer = loop {
        if let Ok(answer) = rx.try_recv() {
            break Some(answer);
        }
        if LaterJar::count(&jar.lookups) > 2 {
            break None;
        }
        patience.tick(|| format!("{} lookups", LaterJar::count(&jar.lookups)));
        std::thread::sleep(LOOK_AGAIN);
    };
    let lookups = LaterJar::count(&jar.lookups);
    // A start still asking ends once the jar has gone.
    drop(jar);
    start.join().expect("the start ends once the jar has gone");
    let refused = answer
        .unwrap_or_else(|| {
            panic!("the start asked the jar again after it sent the kind: {lookups} lookups")
        })
        .expect_err("the start went on past a jar that sent a kind it doesn't know");
    assert!(
        refused.contains(&format!("kind {LATER_KIND}")),
        "the start's refusal doesn't name the kind: {refused}"
    );
}
