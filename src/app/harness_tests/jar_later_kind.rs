//! A tab whose jar sends a critical kind version 1 doesn't name (#1790). The
//! frame rule's client half, at the tab: the owner link closes its
//! connection, so the jar's lease goes with it, says which kind it met, and
//! the tab settles there, never taken back to meet the same kind again. The
//! jar is this build's; a relay at its socket's path adds the kind after
//! each owner's `welcome`, as a later jar's would.

use super::jar_start::{built_jar, jar_app, jar_says, live_tab, short_dir, shows, tabs, type_into};
use super::*;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// The kind a later jar might send: no release knows it.
const LATER_KIND: u8 = 250;
/// A `hello`'s role byte for an owner, and a `welcome`'s kind
/// (`JAR_PROTOCOL.md`, "Version 1 on the wire").
const OWNER: u8 = 1;
const WELCOME: u8 = 64;
/// How many of the loop's pre-`recv` steps the tab is given, once it has met
/// the kind, to show whether it settles or is taken back again: each round a
/// drain, a retake and a landing, a short wait apart.
const SETTLE_ROUNDS: usize = 150;
const ROUND: Duration = Duration::from_millis(20);

/// What the relay saw: owner connections made through it, and those their
/// client closed.
struct Relay {
    owners: Arc<AtomicUsize>,
    closed: Arc<AtomicUsize>,
}

/// One frame read whole from `from`, its length included; `None` at its end.
fn read_frame(from: &mut UnixStream) -> Option<Vec<u8>> {
    let mut len = [0u8; 4];
    from.read_exact(&mut len).ok()?;
    let mut body = vec![0; usize::try_from(u32::from_be_bytes(len)).ok()?];
    from.read_exact(&mut body).ok()?;
    Some([&len[..], &body].concat())
}

/// A frame of [`LATER_KIND`], flagged critical.
fn later_frame() -> Vec<u8> {
    let payload = b"a later jar's notice";
    let len = u32::try_from(payload.len() + 2).expect("a short frame");
    [
        &len.to_be_bytes()[..],
        &[LATER_KIND, spyc_jar::proto::CRITICAL],
        payload,
    ]
    .concat()
}

/// Listen at `at` and carry every connection to the jar at `jar`, the later
/// kind added after each owner's `welcome`.
fn relay(at: &Path, jar: PathBuf) -> Relay {
    let listener = UnixListener::bind(at).expect("bind the relay");
    let owners = Arc::new(AtomicUsize::new(0));
    let closed = Arc::new(AtomicUsize::new(0));
    let (o, c) = (Arc::clone(&owners), Arc::clone(&closed));
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else { return };
            let (o, c, jar) = (Arc::clone(&o), Arc::clone(&c), jar.clone());
            std::thread::spawn(move || carry(client, &jar, &o, &c));
        }
    });
    Relay { owners, closed }
}

/// One connection, carried both ways until either end closes it.
fn carry(mut client: UnixStream, jar: &Path, owners: &AtomicUsize, closed: &AtomicUsize) {
    let Ok(mut upstream) = UnixStream::connect(jar) else {
        return;
    };
    let Some(hello) = read_frame(&mut client) else {
        return;
    };
    // The length, the kind and the flags, the version (u16), then the role.
    let owner = hello.get(8) == Some(&OWNER);
    if owner {
        owners.fetch_add(1, Ordering::SeqCst);
    }
    if upstream.write_all(&hello).is_err() {
        return;
    }
    let Some(first) = read_frame(&mut upstream) else {
        return;
    };
    if client.write_all(&first).is_err() {
        return;
    }
    if owner && first.get(4) == Some(&WELCOME) && client.write_all(&later_frame()).is_err() {
        return;
    }
    let (Ok(mut from_jar), Ok(mut to_client)) = (upstream.try_clone(), client.try_clone()) else {
        return;
    };
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut from_jar, &mut to_client);
        let _ = to_client.shutdown(std::net::Shutdown::Write);
    });
    let _ = std::io::copy(&mut client, &mut upstream);
    if owner {
        closed.fetch_add(1, Ordering::SeqCst);
    }
    let _ = upstream.shutdown(std::net::Shutdown::Both);
}

/// One round of what the loop does before it waits: drain the panes, take
/// back each tab whose lease lapsed (counted), land what has started.
fn round(app: &mut App, retakes: &mut usize) {
    app.drain_pane_output();
    if app.retake_lapsed_tabs() {
        *retakes += 1;
    }
    if app.runtime.pane_starts.wait(Duration::from_millis(5)) {
        let _ = app.apply_pane_starts();
    }
}

/// What the tab says: its screen, its label and its jar's notes.
fn said(app: &mut App) -> String {
    let screen = tabs(app)
        .active()
        .with_screen(crate::pane::engine::TerminalScreen::contents);
    let label = tabs(app).active_info().label.clone();
    let notes = tabs(app).active().take_jar_notes().join(" | ");
    format!("screen {screen:?}, label {label:?}, notes {notes:?}")
}

/// The tab, taken back through the relay once its lease ends, meets the
/// later kind: it lets go of the jar and says why, and is never taken back
/// to meet it again.
#[test]
fn a_tab_that_meets_a_critical_kind_it_does_not_know_lets_go_and_settles() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        type_into(&mut app, b"before\r");
        shows(&mut app, "before");
        let socket = tabs(&mut app)
            .active()
            .jar_socket()
            .expect("a jarred tab")
            .to_path_buf();
        // The jar keeps its lock at the socket's path, so spyc still finds it
        // live there; its own socket moves aside for the relay.
        let real = PathBuf::from(format!("{}.real", socket.display()));
        std::fs::rename(&socket, &real).expect("move the jar's socket aside");
        let relay = relay(&socket, real.clone());
        // The lease ends, as a jar ends a silent owner's: spyc takes the tab
        // back, through the relay.
        tabs(&mut app).active().host.sever_jar();
        let mut retakes = 0;
        let mut patience = crate::patience::Patience::new("the tab taken back through the relay");
        while relay.owners.load(Ordering::SeqCst) == 0 {
            round(&mut app, &mut retakes);
            patience.tick(|| format!("{retakes} retakes; {}", said(&mut app)));
            std::thread::sleep(ROUND);
        }
        for _ in 0..SETTLE_ROUNDS {
            round(&mut app, &mut retakes);
            std::thread::sleep(ROUND);
        }
        let owners = relay.owners.load(Ordering::SeqCst);
        let closed = relay.closed.load(Ordering::SeqCst);
        let owner = jar_says(&real, "owner").unwrap_or_default();
        let says = said(&mut app);
        assert!(
            owners == 1 && closed == 1 && owner.starts_with("none"),
            "settled: one owner connection through the relay, closed by spyc, and the jar \
             ownerless; seen {owners} owner connection(s), {closed} closed by spyc, {retakes} \
             retake(s), the jar's owner {owner:?}; the tab: {says}"
        );
        assert!(
            says.contains(&LATER_KIND.to_string()),
            "the tab says which kind it met: {says}"
        );
    });
}
