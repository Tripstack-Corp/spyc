//! A tab whose jar sends a critical kind version 1 doesn't name (#1790). The
//! frame rule's client half, at the tab: the owner link closes its
//! connection, so the jar's lease goes with it, says which kind it met, and
//! the tab settles there, never taken back to meet the same kind again. The
//! jar is this build's; a relay at its socket's path adds the kind after an
//! owner's `welcome` or partway through its connection, as a later jar's
//! would.

use super::jar_start::{
    built_jar, jar_app, jar_says, land, live_tab, short_dir, shows, tabs, type_into,
};
use super::*;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The kind a later jar might send: no release knows it.
const LATER_KIND: u8 = 250;
/// A `hello`'s role byte for an owner, and a `welcome`'s kind
/// (`JAR_PROTOCOL.md`, "Version 1 on the wire").
const OWNER: u8 = 1;
const WELCOME: u8 = 64;
/// How long the loop's pre-`recv` steps wait between rounds while the test
/// polls for what the tab and its jar say: a poll's pace, never a verdict.
const ROUND: Duration = Duration::from_millis(20);

/// What the relay saw: owner connections made through it, those their client
/// closed, and each owner's connection to its client, for a frame the test
/// adds.
#[derive(Default)]
struct Seen {
    owners: AtomicUsize,
    closed: AtomicUsize,
    to_owners: Mutex<Vec<Arc<Mutex<UnixStream>>>>,
}

/// When the relay adds the later kind to an owner's connection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Adds {
    /// Just after each owner's `welcome`.
    AfterWelcome,
    /// When the test asks ([`Relay::add_later_kind`]).
    WhenAsked,
}

/// A relay at a jar's socket's path. It ends with its test: dropped, it stops
/// its accept, wakes it with one connection and takes its socket away, so
/// nothing reaches it after its test, `TestDir`'s drop among them. A test
/// declares it after its directory, so it goes first, unwinding too.
struct Relay {
    seen: Arc<Seen>,
    at: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Relay {
    /// Send the later kind to every owner connection made through the relay,
    /// as a later jar would partway through one: how many there were.
    fn add_later_kind(&self) -> usize {
        let owners = self.seen.to_owners.lock().unwrap();
        for owner in owners.iter() {
            let _ = owner.lock().unwrap().write_all(&later_frame());
        }
        owners.len()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.at);
        let _ = std::fs::remove_file(&self.at);
    }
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
/// kind added to an owner's as `adds` says.
fn relay(at: &Path, jar: PathBuf, adds: Adds) -> Relay {
    let listener = UnixListener::bind(at).expect("bind the relay");
    let seen = Arc::new(Seen::default());
    let stop = Arc::new(AtomicBool::new(false));
    let (seeing, stopped) = (Arc::clone(&seen), Arc::clone(&stop));
    std::thread::spawn(move || {
        for client in listener.incoming() {
            if stopped.load(Ordering::SeqCst) {
                return;
            }
            let Ok(client) = client else { return };
            let (seeing, jar) = (Arc::clone(&seeing), jar.clone());
            std::thread::spawn(move || carry(client, &jar, adds, &seeing));
        }
    });
    Relay {
        seen,
        at: at.to_path_buf(),
        stop,
    }
}

/// One connection, carried both ways until either end closes it.
fn carry(mut client: UnixStream, jar: &Path, adds: Adds, seen: &Seen) {
    let Ok(mut upstream) = UnixStream::connect(jar) else {
        return;
    };
    let Some(hello) = read_frame(&mut client) else {
        return;
    };
    // The length, the kind and the flags, the version (u16), then the role.
    let owner = hello.get(8) == Some(&OWNER);
    if owner {
        seen.owners.fetch_add(1, Ordering::SeqCst);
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
    let welcomed = owner && first.get(4) == Some(&WELCOME);
    if welcomed && adds == Adds::AfterWelcome && client.write_all(&later_frame()).is_err() {
        return;
    }
    let (Ok(from_jar), Ok(to_client)) = (upstream.try_clone(), client.try_clone()) else {
        return;
    };
    let to_client = Arc::new(Mutex::new(to_client));
    if welcomed {
        seen.to_owners.lock().unwrap().push(Arc::clone(&to_client));
    }
    std::thread::spawn(move || forward(from_jar, &to_client));
    let _ = std::io::copy(&mut client, &mut upstream);
    if owner {
        seen.closed.fetch_add(1, Ordering::SeqCst);
    }
    let _ = upstream.shutdown(std::net::Shutdown::Both);
}

/// The jar's side of one connection, carried to its client a whole frame at a
/// time, so a frame the test adds never lands inside one of the jar's.
fn forward(mut from_jar: UnixStream, to_client: &Mutex<UnixStream>) {
    while let Some(frame) = read_frame(&mut from_jar) {
        if to_client.lock().unwrap().write_all(&frame).is_err() {
            return;
        }
    }
    let _ = to_client
        .lock()
        .unwrap()
        .shutdown(std::net::Shutdown::Write);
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
    let label = tabs(app)
        .active_info()
        .label
        .as_given(crate::pane::tabs::AsGiven::ForTest)
        .to_owned();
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
        let relay = relay(&socket, real.clone(), Adds::AfterWelcome);
        // The lease ends, as a jar ends a silent owner's: spyc takes the tab
        // back, through the relay.
        tabs(&mut app).active().host.sever_jar();
        let mut retakes = 0;
        let mut patience = crate::patience::Patience::new("the tab taken back through the relay");
        while relay.seen.owners.load(Ordering::SeqCst) == 0 {
            round(&mut app, &mut retakes);
            patience.tick(|| format!("{retakes} retakes; {}", said(&mut app)));
            std::thread::sleep(ROUND);
        }
        // Settled: the jar names no owner, as it does once it has read the end
        // of what its owner sent, and the tab says which kind it met; or the
        // tab was taken back again, a second owner connection through the
        // relay, which the rule never does on spyc's own.
        let mut patience = crate::patience::Patience::new(
            "the jar to name no owner and the tab to say which kind it met, or a second owner \
             connection",
        );
        loop {
            round(&mut app, &mut retakes);
            if relay.seen.owners.load(Ordering::SeqCst) > 1 {
                break;
            }
            let owner = jar_says(&real, "owner").unwrap_or_default();
            let says = said(&mut app);
            if owner.starts_with("none") && says.contains(&LATER_KIND.to_string()) {
                // One more round, so a retake would be seen.
                round(&mut app, &mut retakes);
                break;
            }
            patience
                .tick(|| format!("{retakes} retakes; the jar's owner {owner:?}; the tab: {says}"));
            std::thread::sleep(ROUND);
        }
        let owners = relay.seen.owners.load(Ordering::SeqCst);
        let closed = relay.seen.closed.load(Ordering::SeqCst);
        let owner = jar_says(&real, "owner").unwrap_or_default();
        let says = said(&mut app);
        assert!(
            owners == 1 && closed == 1 && owner.starts_with("none"),
            "settled: one owner connection through the relay, closed by spyc, and the jar \
             ownerless; seen {owners} owner connection(s), {closed} closed by spyc, {retakes} \
             retake(s), the jar's owner {owner:?}; the tab: {says}"
        );
        // A soft wrap may fall inside the words.
        assert!(
            says.replace('\n', "").contains(&format!(
                "this tab's jar sent a message this spyc doesn't know (kind {LATER_KIND})"
            )),
            "the tab doesn't say which kind it met in the ruled words: {says}"
        );
        // Never taken back on spyc's own: its lease doesn't read as lapsed,
        // which is what a take-back on a timer waits for.
        assert!(
            !tabs(&mut app).active().lease_lapsed(),
            "the tab's lease reads as lapsed, so spyc would take it back on its own: {says}"
        );
    });
}

/// #1790's loop at its root: a live tab whose own owner link meets the later
/// kind lets go of its jar, and the loop's take-back of a lapsed lease
/// (`retake_lapsed_tabs`) never takes it back on spyc's own, however many
/// passes it makes. The tab is first taken back through the relay, so its
/// link runs through it; the relay adds the kind once the tab is live there.
#[test]
fn a_live_tab_whose_own_link_meets_a_critical_kind_is_never_taken_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        let socket = tabs(&mut app)
            .active()
            .jar_socket()
            .expect("a jarred tab")
            .to_path_buf();
        let real = PathBuf::from(format!("{}.real", socket.display()));
        std::fs::rename(&socket, &real).expect("move the jar's socket aside");
        let relay = relay(&socket, real, Adds::WhenAsked);
        // The tab's lease ends and spyc takes it back, through the relay.
        tabs(&mut app).active().host.sever_jar();
        let mut patience = crate::patience::Patience::new("the tab's lease to lapse");
        loop {
            app.drain_pane_output();
            if tabs(&mut app).active().lease_lapsed() {
                break;
            }
            patience.tick(|| said(&mut app));
            std::thread::sleep(ROUND);
        }
        assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
        land(&mut app);
        type_into(&mut app, b"live\r");
        shows(&mut app, "live");
        let through = relay.seen.owners.load(Ordering::SeqCst);
        assert_eq!(
            through, 1,
            "premise: the tab's own link runs through the relay"
        );
        assert_eq!(relay.add_later_kind(), 1, "premise: one owner connection");
        let mut patience = crate::patience::Patience::new("the tab's own link to end on the kind");
        loop {
            app.drain_pane_output();
            let pane = tabs(&mut app).active_mut();
            pane.try_harvest_exit_status();
            if pane.is_closed() && pane.exit_status().is_some() {
                break;
            }
            patience.tick(|| said(&mut app));
            std::thread::sleep(ROUND);
        }
        // The loop's passes: each takes back every tab whose lease lapsed, and
        // one taken back lands before the next pass.
        let mut retakes = 0;
        for _ in 0..3 {
            app.drain_pane_output();
            if app.retake_lapsed_tabs() {
                retakes += 1;
                land(&mut app);
            }
        }
        let owners = relay.seen.owners.load(Ordering::SeqCst);
        assert!(
            retakes == 0 && owners == 1,
            "the tab was taken back on spyc's own after its link met the kind: {retakes} \
             retake(s), {owners} owners' hellos through the relay; the tab: {}",
            said(&mut app)
        );
    });
}
