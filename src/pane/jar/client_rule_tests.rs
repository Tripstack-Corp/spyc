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
        sources
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, src)| crate::guard_support::production_half(src))
            .unwrap_or_else(|| panic!("{path} is missing: point the guard at the client rule"))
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

/// #1790, the client rule on a tab's own connection: a jar that sends a
/// critical kind spyc doesn't know has the connection closed under it, and
/// the tab stays `[detached]`, its screen naming the kind, its program
/// running on in the jar. Its lease isn't taken for lapsed, so nothing takes
/// the tab back on its own or on a timer.
#[test]
fn a_tab_whose_jar_sends_an_unknown_critical_kind_stays_detached_naming_it() {
    use crate::pane::pty_host::PtyEvent;
    let (mut jar, mut host) = super::fake::host_in_fake_jar(std::process::id());
    jar.send_raw(&[0, 0, 0, 2, LATER_KIND, spyc_jar::proto::CRITICAL]);
    let rx = host.event_rx.take().expect("the host's output");
    let mut shown = Vec::new();
    loop {
        match rx.recv_timeout(super::fake::WAIT) {
            Ok(PtyEvent::Bytes(b)) => shown.extend(b),
            Ok(PtyEvent::Closed) => break,
            Err(e) => panic!(
                "the tab never closed; it showed {:?}: {e}",
                String::from_utf8_lossy(&shown)
            ),
        }
    }
    let shown = String::from_utf8_lossy(&shown);
    assert!(
        shown.contains(&met_screen(LATER_KIND)),
        "the tab's screen isn't the ruled one: {shown:?}"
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

/// A place in `dir` whose jars these tests never start.
fn place_in(dir: &Path) -> super::place::Place {
    super::place::Place {
        binary: std::path::PathBuf::from("/nonexistent"),
        dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
        tokens: dir.join("tokens"),
        hold: super::place::HOLD,
        repaint_hold: std::time::Duration::from_secs(2),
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
                    if let Later::AfterOneLookup = later {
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
                if lookups.fetch_add(1, SeqCst) == 0 {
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
    let ended = super::end_held(&place, &socket, None, None);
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
        replay_from: None,
        exit_linger: None,
        watch: Some(watch),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let asked = socket.clone();
    let back = std::thread::spawn(move || {
        let back = super::take::back(&spec, &asked, (24, 80));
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
        std::thread::sleep(std::time::Duration::from_millis(5));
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
        let found = super::orphans::find(Some(place.clone()));
        drop(host);
        let offered: Vec<(&Path, &str)> = found
            .iter()
            .map(|o| (o.socket.as_path(), o.is.as_str()))
            .collect();
        assert_eq!(offered, vec![(socket.as_path(), is)], "{is}: {found:?}");
    }
}
