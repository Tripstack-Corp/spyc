//! When a tab's jar is sent a snapshot, by where the jar is and how much its
//! log keeps (#2834).

use super::*;
use crate::pane::jar::fake::{
    FakeJar, Heard, host_in_fake_jar, host_in_far_jar, host_in_far_jar_on,
};
use crate::pane::pty_host::{PtyEvent, PtyHost};

/// The log of a jar this spyc starts on another host.
const FAR_RING: u64 = 6 << 20;
/// The log of a jar started with no `--ring`.
const OLD_RING: u64 = 4 << 20;

/// What a jar whose log keeps `ring` bytes says of it.
fn log_of(ring: u64) -> [(String, String); 1] {
    let log = format!("0 of {ring} bytes held, 0 printed, from 0");
    [("log".into(), log)]
}

/// A tab whose jar has a snapshot of all its program printed.
struct Copied {
    jar: FakeJar,
    host: PtyHost,
    snapshotter: Snapshotter,
    parser: Mutex<PaneEngine>,
    printed: u64,
    /// The bytes of the snapshot's two forms.
    held: u64,
    /// As long ago as any schedule waits for.
    past: Instant,
}

impl Copied {
    /// A tab whose jar is on another host and keeps `ring` bytes, or is here.
    /// What a far jar says of itself has been heard.
    fn new(ring: Option<u64>) -> Self {
        let (jar, host) = match ring {
            None => host_in_fake_jar(std::process::id()),
            Some(_) => host_in_far_jar(0),
        };
        let mut tab = Self::around(jar, host, ring);
        tab.takes_one("the first snapshot");
        tab
    }

    /// A tab whose jar is on `far`, at the end of a link that carries
    /// `rate` bytes a second (0: no limit), and keeps what a far jar keeps.
    /// Its first snapshot was sent, and the jar has answered all before it.
    fn over(far: &str, rate: u64) -> Self {
        let (jar, host) = host_in_far_jar_on(0, far);
        jar.reads_at(rate);
        Self::first_to(jar, host)
    }

    /// A tab whose far `jar` was sent its first snapshot, as [`Self::over`].
    fn first_to(jar: FakeJar, host: PtyHost) -> Self {
        let mut tab = Self::around(jar, host, Some(FAR_RING));
        // A first snapshot about a ninth of a full one: the time it shows on a
        // fast link may be a loaded machine's, and the full one goes all the
        // same.
        tab.prints(long_lines(1000).as_bytes());
        tab.takes_one("the first snapshot");
        assert_eq!(
            tab.sent_before_resize((30, 100)),
            0,
            "premise: one snapshot"
        );
        tab
    }

    /// [`Self::new`] around `jar` and `host`, no snapshot taken yet.
    fn around(jar: FakeJar, host: PtyHost, ring: Option<u64>) -> Self {
        let sink = host.snapshot_sink().expect("a host around a jar has one");
        if let Some(ring) = ring {
            sink.0.copies.ring.described(&log_of(ring));
        }
        let snapshotter = Snapshotter::new(sink);
        let past = (snapshotter.last_taken.checked_sub(WHILE_FLOWING))
            .expect("the machine has been up that long");
        let mut tab = Self {
            jar,
            host,
            snapshotter,
            parser: Mutex::new(<PaneEngine as Engine>::new(24, 80, SCROLLBACK_ROWS)),
            printed: 0,
            held: 0,
            past,
        };
        tab.prints("a line of output\r\n".repeat(500).as_bytes());
        let noted = tab.snapshotter.note_replay(&tab.parser);
        assert!(noted.is_some(), "premise: nothing was replayed");
        tab
    }

    /// Resize the tab to `(rows, cols)`, and say the bytes of the snapshots
    /// the jar was sent before the resize: it reads frames in order, so it
    /// has answered every ping sent before it, and the tab reads those
    /// answers before what is printed next.
    fn sent_before_resize(&mut self, (rows, cols): (u16, u16)) -> u64 {
        self.host.resize(rows, cols).expect("the jar takes a size");
        let mut parser = self.parser.lock().expect("the parser");
        parser.screen_mut().set_size(rows, cols);
        drop(parser);
        let mut sent = 0;
        loop {
            match self.jar.next() {
                Msg::Resize { .. } => return sent,
                Msg::StoreSnapshot(s) => sent += s.blob.len() as u64,
                _ => {}
            }
        }
    }

    /// The program prints until the scrollback is full.
    fn fills_scrollback(&mut self) {
        let lines = long_lines(500);
        for _ in 0..SCROLLBACK_ROWS / 500 {
            self.prints(lines.as_bytes());
        }
    }

    /// A snapshot is due, and is taken, whether it is sent or not.
    fn ticks_due(&mut self, what: &str) {
        assert!(self.is_due(), "{what} isn't due");
        // Two at a time across every pane: another test's may be under way.
        crate::patience::until(what, QUIET / 100, || {
            self.snapshotter.last_taken = self.past;
            self.snapshotter.tick(&self.parser, true);
            self.snapshotter.taken == self.snapshotter.parsed
        });
    }

    /// The jar goes with what it was sent unread, and the tab hears its end.
    fn jar_vanishes(self) {
        self.jar.vanish();
        let rx = self.host.event_rx.as_ref().expect("the host's output");
        while let Ok(PtyEvent::Bytes(_)) = rx.recv() {}
    }

    /// The program prints `bytes`, and the tab reads them.
    fn prints(&mut self, bytes: &[u8]) {
        self.jar.send(&Msg::Output {
            offset: self.printed,
            bytes: bytes.to_vec(),
        });
        self.printed += bytes.len() as u64;
        let rx = self.host.event_rx.as_ref().expect("the host's output");
        let mut left = bytes.len();
        while left > 0 {
            let PtyEvent::Bytes(b) = rx.recv().expect("the output goes on") else {
                panic!("the output ended with {left} bytes to come");
            };
            self.parser.lock().expect("the parser").process(&b);
            self.snapshotter.parsed(b.len());
            left -= b.len();
        }
    }

    /// Whether a snapshot is due, the last one and the last bytes long ago.
    fn is_due(&mut self) -> bool {
        (self.snapshotter.last_taken, self.snapshotter.last_bytes) = (self.past, self.past);
        self.snapshotter.next_due(true).is_some()
    }

    /// A snapshot of all that was printed is due, and is taken.
    fn takes_one(&mut self, what: &str) {
        assert!(self.is_due(), "{what} isn't due");
        // Two at a time across every pane: another test's may be under way.
        crate::patience::until(what, QUIET / 100, || {
            self.snapshotter.last_taken = self.past;
            self.snapshotter.tick(&self.parser, true);
            self.snapshotter.taken == self.snapshotter.parsed
        });
        self.held = 0;
        for form in ["binary", "portable"] {
            loop {
                match self.jar.next() {
                    Msg::StoreSnapshot(s) => {
                        self.held += s.blob.len() as u64;
                        break;
                    }
                    Msg::Ack { .. } => {}
                    other => panic!("no {form} form of {what}: {other:?}"),
                }
            }
        }
    }
}

/// A snapshot of a tab on another host crosses the link, so one is due there
/// only once as much was printed since the last as that one held: the jar
/// keeps every byte printed after its last snapshot, so nothing is lost
/// meanwhile.
#[test]
fn a_far_tab_has_no_snapshot_due_for_a_byte_more() {
    let mut tab = Copied::new(Some(FAR_RING));
    tab.prints(b"x");
    assert!(
        !tab.is_due(),
        "one byte more is due a whole snapshot over the link"
    );
    let held = usize::try_from(tab.held).expect("a snapshot fits in memory");
    tab.prints(&vec![b'y'; held - 2]);
    assert!(!tab.is_due(), "due a byte before as much was printed");
    tab.prints(b"z");
    tab.takes_one("a snapshot once as much was printed");
    tab.jar.vanish();
}

/// A snapshot costs a local jar no link: every second of quiet and five
/// seconds of output has one, however little was printed.
#[test]
fn a_local_tab_has_a_snapshot_due_for_a_byte_more() {
    let mut tab = Copied::new(None);
    tab.prints(b"x");
    tab.takes_one("a local tab's snapshot after one byte");
    tab.jar.vanish();
}

/// A jar on another host that an older spyc started keeps less, so with an
/// older snapshot what is printed with no spyc there would reach its end
/// sooner.
#[test]
fn a_far_jar_that_keeps_less_has_a_snapshot_due_for_a_byte_more() {
    let mut tab = Copied::new(Some(OLD_RING));
    tab.prints(b"x");
    tab.takes_one("an older far jar's snapshot after one byte");
    tab.jar.vanish();
}

/// The largest snapshot is replaced once 2 MiB was printed: past that the
/// jar's log would hold too little of what is printed with no spyc there.
#[test]
fn a_far_tabs_snapshot_is_never_more_than_two_mebibytes_behind() {
    let copies = Copies::default();
    copies.ring.described(&log_of(FAR_RING));
    copies.sent(100, 6 << 20, (24, 80));
    let after = |n: u64| copies.wants(100 + n, (24, 80));
    assert!(!after((2 << 20) - 1));
    assert!(after(2 << 20));
}

/// A replay parses what was printed at the size it ends at, so a tab that
/// changed size has a snapshot as soon as a local one does.
#[test]
fn a_far_tab_resized_has_a_snapshot_due_for_a_byte_more() {
    let mut tab = Copied::new(Some(FAR_RING));
    tab.host.resize(30, 100).expect("the jar takes a size");
    tab.parser
        .lock()
        .expect("the parser")
        .screen_mut()
        .set_size(30, 100);
    while !matches!(tab.jar.next(), Msg::Resize { .. }) {}
    tab.prints(b"x");
    tab.takes_one("a resized tab's snapshot after one byte");
    tab.prints(b"x");
    assert!(!tab.is_due(), "due again, its size as it was");
    // There and back, with what was printed at another size in between.
    for (rows, cols) in [(24, 80), (30, 100)] {
        tab.host.resize(rows, cols).expect("the jar takes a size");
        while !matches!(tab.jar.next(), Msg::Resize { .. }) {}
        tab.prints(b"x");
    }
    tab.takes_one("the snapshot of a tab that has its old size again");
    tab.jar.vanish();
}

/// A resize makes a far tab's snapshot due with nothing more printed. The
/// tab's worker, which a quiet tab's output alone wakes, takes it all the
/// same: else what was printed since the last stays in the jar's log for a
/// take-back to replay at another size.
#[test]
fn a_far_tab_resized_in_a_silence_has_its_snapshot() {
    let (mut jar, host) = host_in_far_jar(0);
    let sink = host.snapshot_sink().expect("a host around a jar has one");
    sink.0.copies.ring.described(&log_of(FAR_RING));
    let engine = <PaneEngine as Engine>::new(24, 80, SCROLLBACK_ROWS);
    let mut pane = crate::pane::Pane::adopt(host, engine, Arc::new(|| {}));
    let mut printed = 0;
    let mut prints = |jar: &mut FakeJar, bytes: &[u8]| {
        jar.send(&Msg::Output {
            offset: printed,
            bytes: bytes.to_vec(),
        });
        printed += bytes.len() as u64;
        printed
    };
    let to = prints(&mut jar, "a line of output\r\n".repeat(500).as_bytes());
    let stored = |jar: &FakeJar, what: &str| loop {
        match jar.heard_for(what) {
            Heard::Frame(Msg::StoreSnapshot(s)) => break s,
            Heard::Frame(_) => {}
            Heard::Closed => panic!("the connection closed before {what}"),
        }
    };
    for form in ["binary", "portable"] {
        assert_eq!(
            stored(&jar, form).offset,
            to,
            "the first snapshot's {form} form"
        );
    }
    // Waits for output alone once the snapshot is taken, and again once the
    // byte is parsed: before it, each wait was the snapshot's.
    let waits = Arc::clone(&pane.worker.waits);
    let idle = |more_than: usize| {
        let w = waits.lock().unwrap_or_else(PoisonError::into_inner);
        (w.len() > more_than && w.last() == Some(&None)).then_some(w.len())
    };
    crate::patience::until("the worker to wait for output alone", QUIET / 100, || {
        idle(0).is_some()
    });
    let before = idle(0).expect("waits for output alone");
    let to = prints(&mut jar, b"x");
    crate::patience::until("the byte parsed, no snapshot due", QUIET / 100, || {
        idle(before).is_some()
    });
    pane.resize(30, 100).expect("the jar takes a size");
    let s = loop {
        let s = stored(&jar, "the resized tab's snapshot");
        if s.offset == to {
            break s;
        }
    };
    assert_eq!((s.rows, s.cols), (30, 100));
    jar.vanish();
    drop(pane);
}

/// What a link the tests call slow carries a second: a snapshot of a full
/// scrollback takes it many times a jar's lease.
const SLOW: u64 = 64 << 10;

/// `n` lines of 72 characters.
fn long_lines(n: usize) -> String {
    format!("{}\r\n", "a longer line of output ".repeat(3)).repeat(n)
}

/// A snapshot larger than the link to its host carries well within the jar's
/// lease isn't sent: every tab there would wait behind it, and its jar let
/// it go. The jar keeps what was printed since the one it holds.
#[test]
fn a_far_tab_sends_no_snapshot_its_link_carries_too_slowly() {
    let mut tab = Copied::over("slow-link", SLOW);
    tab.fills_scrollback();
    tab.ticks_due("a snapshot of a full scrollback");
    let sent = tab.sent_before_resize((24, 80));
    assert_eq!(
        sent, 0,
        "a snapshot of {sent} bytes sent over a link of {SLOW} a second, after one of {}",
        tab.held
    );
    tab.jar.vanish();
}

/// The same when the jar's answers come together, as they do when they wait
/// behind its output on a link busy both ways: how far apart they come says
/// nothing of how long the snapshot between them took.
#[test]
fn a_far_tab_whose_answers_wait_behind_output_sends_no_snapshot_its_link_carries_too_slowly() {
    let (jar, host) = host_in_far_jar_on(0, "busy-link");
    jar.reads_at(SLOW);
    jar.answers_behind_output();
    let mut tab = Copied::first_to(jar, host);
    tab.fills_scrollback();
    tab.ticks_due("a snapshot of a full scrollback");
    let sent = tab.sent_before_resize((24, 80));
    assert_eq!(
        sent, 0,
        "a snapshot of {sent} bytes sent over a link of {SLOW} a second, after one of {}",
        tab.held
    );
    tab.jar.vanish();
}

/// The same snapshot over a link that carries it at once is sent.
#[test]
fn a_far_tab_sends_its_snapshot_over_a_fast_link() {
    let mut tab = Copied::over("fast-link", 0);
    tab.fills_scrollback();
    tab.ticks_due("a snapshot of a full scrollback");
    let sent = tab.sent_before_resize((24, 80));
    eprintln!("snapshots: {} bytes, then {sent} full", tab.held);
    assert!(
        sent > 0,
        "no snapshot of a full scrollback over a fast link"
    );
    tab.jar.vanish();
}

/// On `far`, a snapshot of a full scrollback whose connection was lost before
/// the jar had read it, as a jar that let its owner go does.
fn lost_on_the_way(far: &str) {
    let mut tab = Copied::over(far, 0);
    tab.fills_scrollback();
    let _reads = tab.jar.hold();
    tab.ticks_due("a snapshot of a full scrollback");
    let sink = tab
        .host
        .snapshot_sink()
        .expect("a host around a jar has one");
    // The jar reads none of it, so not all of it can be written.
    let queued = sink.0.out.queued();
    drop(sink);
    assert!(queued > 0, "premise: the snapshot was sent");
    tab.jar_vanishes();
}

/// A tab taken back after its snapshot was lost on the way has the same one
/// due, and it isn't sent: it would lose the link again.
#[test]
fn a_far_tab_taken_back_sends_no_snapshot_lost_on_the_way() {
    lost_on_the_way("lost-link");
    let (jar, host) = host_in_far_jar_on(0, "lost-link");
    let mut tab = Copied::around(jar, host, Some(FAR_RING));
    tab.fills_scrollback();
    tab.ticks_due("the snapshot that was lost");
    let sent = tab.sent_before_resize((30, 100));
    assert_eq!(sent, 0, "a snapshot of {sent} bytes sent again");
    tab.jar.vanish();
}

/// Once a smaller snapshot crossed that link at once, the larger one goes.
#[test]
fn a_snapshot_lost_on_the_way_goes_once_the_link_shows_it_carries_it() {
    lost_on_the_way("found-link");
    let mut tab = Copied::over("found-link", 0);
    tab.fills_scrollback();
    tab.ticks_due("the snapshot that was lost");
    let sent = tab.sent_before_resize((24, 80));
    assert!(sent > 0, "no snapshot once the link carried one at once");
    tab.jar.vanish();
}

/// After a while the same one goes again, once: lost again, it is waited for
/// anew (#2860).
#[test]
fn a_snapshot_lost_on_the_way_goes_once_more_after_a_while() {
    lost_on_the_way("later-link");
    for lost_again in [true, false] {
        carried::a_while_later("later-link");
        let (jar, host) = host_in_far_jar_on(0, "later-link");
        let mut tab = Copied::around(jar, host, Some(FAR_RING));
        tab.fills_scrollback();
        let reads = lost_again.then(|| tab.jar.hold());
        tab.ticks_due("the snapshot that was lost");
        if reads.is_some() {
            let sink = tab.host.snapshot_sink().expect("a jar's host has one");
            let queued = sink.0.out.queued();
            drop(sink);
            assert!(queued > 0, "the snapshot isn't tried again after a while");
            tab.jar_vanishes();
            let (jar, host) = host_in_far_jar_on(0, "later-link");
            tab = Copied::around(jar, host, Some(FAR_RING));
            tab.fills_scrollback();
            tab.ticks_due("the snapshot lost twice");
            let sent = tab.sent_before_resize((30, 100));
            assert_eq!(sent, 0, "{sent} bytes sent again at once");
        } else {
            let sent = tab.sent_before_resize((30, 100));
            assert!(sent > 0, "no snapshot after another while");
        }
        tab.jar.vanish();
    }
}
