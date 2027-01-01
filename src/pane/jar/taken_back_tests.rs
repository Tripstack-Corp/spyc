//! A tab taken back in the middle of its program's output, or at its end, by
//! an owner that says where it reads from: every byte comes once.

use std::path::Path;

use spyc_jar::proto::{Msg, SNAPSHOT_BINARY, SNAPSHOT_VT, Snapshot};

use super::ack_tests::{NAME, POLL, asked_host, asks_for, bare_owner, read_until, reads_to};
use super::fake::{fake_jar_with, host_from};
use super::tests::{
    END, TAB, built_jar, log_printed_and_base, new_spec, pane_in, place_in, screen, short_dir,
    shows, spawn_spec, waited_for,
};
use super::{Place, Spec, UPGRADE_WAIT, UpgradeAnswer};
use crate::pane::pty_host::{PtyEvent, PtyHost};
use crate::patience::Patience;

/// A jar's window, and how much of its output it keeps.
const WINDOW: u64 = 1 << 20;
const RING: u64 = 4 << 20;
/// The most a jar reads of its program at once.
const READ: u64 = 8 << 10;

/// The spec of the next owner of the jar at `socket`.
fn next_owner(place: &Place, socket: &Path, replay_from: Option<u64>) -> Spec {
    Spec {
        adopt: Some(socket.to_path_buf()),
        retake: true,
        replay_from,
        ..new_spec(place, NAME)
    }
}

/// `host` goes as a killed spyc does, its jar and program running on.
fn goes(host: PtyHost) {
    host.sever_jar();
    std::mem::forget(host);
}

/// Type a line that asks the program for `n` bytes.
fn asks(owner: &spyc_jar::client::Client, n: u64) {
    let bytes = format!("{n}\n").into_bytes();
    owner.send(&Msg::Input { bytes }).unwrap();
}

/// `owner`'s requests so far are done, once the jar answers this one.
fn heard_all(owner: &mut spyc_jar::client::Client) {
    owner.send(&Msg::Ping { n: 77 }).unwrap();
    let mut patience = Patience::new("the jar's answer");
    while !matches!(owner.recv(POLL).unwrap(), Some(Msg::Pong { n: 77 })) {
        patience.tick(|| "no pong".to_string());
    }
}

/// The first frames of an owner whose jar runs here or on another host: it
/// acknowledges what it holds, and no more.
#[test]
fn an_owner_acknowledges_only_what_it_holds() {
    for far in [None, Some("box")] {
        let pid = std::process::id();
        let (jar, _host) = fake_jar_with(pid, 9, |socket| host_from(socket, 5, 9, far));
        // The fake jar keeps the `Replay` before it to itself.
        assert_eq!(jar.next(), Msg::Ack { offset: 5 }, "{far:?}");
    }
}

/// The numbers from 0 to `n`, `n` left out, nine digits and `end` each.
fn numbered(n: usize, end: char) -> String {
    use std::fmt::Write as _;
    (0..n).fold(String::new(), |mut all, i| {
        write!(all, "{i:09}{end}").unwrap();
        all
    })
}

/// The jar keeps the furthest acknowledgement: one from an older byte takes
/// nothing back, and one past the newest counts as the newest.
#[test]
fn an_acknowledgement_never_goes_back_nor_past_the_newest_byte() {
    let dir = short_dir();
    let place = place_in(dir.path(), built_jar());
    let host = asked_host(new_spec(&place, NAME), dir.path());
    read_until(&host, "ready", |got| got.ends_with(b"ready\r\n"));
    let socket = host.jar_socket().unwrap().to_path_buf();
    goes(host);

    let (mut owner, from) = bare_owner(&place, &socket);
    let end = from + WINDOW;
    owner.send(&Msg::Replay { from }).unwrap();
    // The one before may have gone with its last bytes unacknowledged.
    owner.send(&Msg::Ack { offset: from }).unwrap();
    asks(&owner, WINDOW);
    reads_to(&mut owner, end);
    owner.send(&Msg::Ack { offset: end }).unwrap();
    heard_all(&mut owner);
    drop(owner);

    let (mut owner, head) = bare_owner(&place, &socket);
    assert_eq!(head, end, "premise: all of it was printed");
    owner.send(&Msg::Replay { from: end }).unwrap();
    owner.send(&Msg::Ack { offset: from }).unwrap();
    // The jar looks at its window before each read: the first of these is
    // already waited for, the second is read only with room.
    for n in 1..=3 {
        asks(&owner, 5);
        reads_to(&mut owner, end + n * 5);
    }
    owner.send(&Msg::Ack { offset: u64::MAX }).unwrap();
    asks(&owner, WINDOW - 1);
    reads_to(&mut owner, end + 15 + WINDOW - 1);
    drop(owner);
    let mut last = asked_host(next_owner(&place, &socket, None), dir.path());
    last.shutdown(END);
}

/// A tab whose stored screen ends at the newest byte, which its last owner
/// read and never acknowledged, prints on past an upgrade. The screen's other
/// form is an older one, as where a spyc goes between storing the two: with
/// both at the newest byte the jar holds nothing before it, and counts the
/// next owner from there by itself.
#[test]
fn a_tab_whose_screen_ends_at_the_newest_byte_prints_on_past_an_upgrade() {
    let dir = short_dir();
    let place = place_in(dir.path(), built_jar());
    let host = asked_host(new_spec(&place, NAME), dir.path());
    read_until(&host, "ready", |got| got.ends_with(b"ready\r\n"));
    let socket = host.jar_socket().unwrap().to_path_buf();
    goes(host);

    let (mut owner, from) = bare_owner(&place, &socket);
    owner.send(&Msg::Replay { from }).unwrap();
    // The one before may have gone with its last bytes unacknowledged.
    owner.send(&Msg::Ack { offset: from }).unwrap();
    asks(&owner, WINDOW);
    let end = from + WINDOW;
    reads_to(&mut owner, end);
    for (format, offset) in [(SNAPSHOT_BINARY, from), (SNAPSHOT_VT, end)] {
        let screen = Snapshot {
            format,
            offset,
            rows: 24,
            cols: 80,
            blob: b"held".to_vec(),
        };
        owner.send(&Msg::StoreSnapshot(screen)).unwrap();
    }
    heard_all(&mut owner);
    drop(owner);

    let mut back = asked_host(next_owner(&place, &socket, None), dir.path());
    let jar = back.jar_signals().unwrap();
    let answer = jar.upgrade(&built_jar(), UPGRADE_WAIT);
    assert!(
        matches!(answer, UpgradeAnswer::Upgraded(_)),
        "premise: {answer:?}"
    );
    asks_for(&mut back, 5);
    back.shutdown(END);
}

/// A tab taken back from before the oldest byte its jar still holds has all
/// the jar holds, once, and its program prints on.
#[test]
fn a_tab_taken_back_after_a_gap_has_the_rest_once_and_prints_on() {
    let dir = short_dir();
    let place = place_in(dir.path(), built_jar());
    let host = asked_host(new_spec(&place, NAME), dir.path());
    read_until(&host, "ready", |got| got.ends_with(b"ready\r\n"));
    let socket = host.jar_socket().unwrap().to_path_buf();
    goes(host);
    let (mut owner, from) = bare_owner(&place, &socket);
    let much = RING + 2 * WINDOW;
    asks(&owner, much);
    heard_all(&mut owner);
    drop(owner);
    waited_for("the program to print past the ring", || {
        log_printed_and_base(&socket).0 == from + much
    });
    let (head, base) = log_printed_and_base(&socket);
    assert!(base > from, "premise: the jar dropped bytes");

    let mut back = asked_host(next_owner(&place, &socket, Some(from)), dir.path());
    let held = usize::try_from(head - base).unwrap();
    // The byte that ends a sequence the gap cut, then what the jar holds.
    read_until(&back, "all the jar holds", |got| {
        assert!(got.len() <= held + 1, "{} of {held} bytes", got.len());
        got.len() == held + 1
    });
    asks_for(&mut back, 3 << 20);
    asks_for(&mut back, 1);
    back.shutdown(END);
}

/// 50 MB printed while the spyc that reads it is replaced five times, the
/// jar upgraded in the middle: each byte comes once, in its place.
#[test]
fn fifty_megabytes_come_whole_through_five_owners_gone() {
    const EACH: usize = 10;
    const ALL: usize = 50_000_000;
    let dir = short_dir();
    let place = place_in(dir.path(), built_jar());
    let file = dir.path().join("numbers");
    let all = numbered(ALL / EACH, ' ');
    std::fs::write(&file, &all).unwrap();
    let all = all.into_bytes();
    let command = format!("cat {}", file.display());
    let start = |spec: Spec| {
        let spec = Spec {
            // As a capture's: the program waits rather than lose a byte.
            exit_linger: Some(spyc_jar::cli::UNTIL_READ),
            ..spec
        };
        let forget = crate::pane::earlier::Forget::default();
        spawn_spec(spec, &forget, &command, dir.path()).unwrap()
    };
    let mut host = start(new_spec(&place, NAME));
    let socket = host.jar_socket().unwrap().to_path_buf();
    let mut read = 0;
    // How far the jar was told for sure that its output was read.
    let mut told = 0;
    for gone in 1..=5 {
        // What the jar had printed as this owner came.
        let came = host.jar_signals().unwrap().0.gate.live_from();
        let upgrading = (gone == 3).then(|| {
            let jar = host.jar_signals().unwrap();
            std::thread::spawn(move || jar.upgrade(&built_jar(), UPGRADE_WAIT))
        });
        let until = ALL / 10 * gone;
        reads_in_place(&host, &all, &mut read, |read| {
            read >= until
                && upgrading
                    .as_ref()
                    .is_none_or(std::thread::JoinHandle::is_finished)
        });
        if let Some(answer) = upgrading.map(|u| u.join().unwrap()) {
            assert!(matches!(answer, UpgradeAnswer::Upgraded(_)), "{answer:?}");
        }
        let from = let_go(host, &all, &mut read);
        // At most a window of what it read, and one read more, was not yet
        // acknowledged, once the program had printed on for it. Of what the
        // jar held as it came, a whole ring of it, none may have been.
        if from > came + READ {
            told = from - WINDOW - READ;
        }
        // The program prints on past this, then waits for room.
        let full = told + RING - READ;
        assert!(
            full < ALL as u64,
            "premise: owner {gone} goes in the middle"
        );
        crate::patience::until_seen(
            "the program to fill what its jar keeps",
            POLL,
            || log_printed_and_base(&socket).0 >= full,
            || {
                let (printed, base) = log_printed_and_base(&socket);
                format!(
                    "owner {gone} came at {came} and read to {from}; \
                     {printed} printed, held from {base}, {full} awaited"
                )
            },
        );
        host = start(next_owner(&place, &socket, Some(from)));
    }
    reads_in_place(&host, &all, &mut read, |read| read == ALL);
    host.shutdown(END);
}

/// The jar of `host` lets it go, its program running on: where the next owner
/// reads from, as a capture is taken back (`App::drain_pending_capture`). What
/// `host` acknowledged runs ahead of `read`, and its jar needn't keep any of
/// that, so it is read to its end first.
fn let_go(mut host: PtyHost, all: &[u8], read: &mut usize) -> u64 {
    host.sever_jar();
    assert!(!reads_on(&host, all, read, |_| false));
    let (_, from) = host.lapsed_lease().expect("its jar runs on");
    assert_eq!(from, *read as u64, "where the next owner reads from");
    std::mem::forget(host);
    from
}

/// Read `host`'s output, which is `all` from `read` on, until `enough`.
fn reads_in_place(host: &PtyHost, all: &[u8], read: &mut usize, enough: impl Fn(usize) -> bool) {
    let more = reads_on(host, all, read, enough);
    assert!(more, "the output ended at {read}");
}

/// Read `host`'s output, which is `all` from `read` on, until `enough` or its
/// end: whether it goes on.
fn reads_on(host: &PtyHost, all: &[u8], read: &mut usize, enough: impl Fn(usize) -> bool) -> bool {
    let rx = host.event_rx.as_ref().expect("the output");
    let mut patience = Patience::new("the numbers");
    while !enough(*read) {
        match rx.recv_timeout(POLL) {
            Ok(PtyEvent::Bytes(b)) => {
                let end = *read + b.len();
                assert!(
                    all.get(*read..end) == Some(&b[..]),
                    "not what is at {read}: {} bytes came, {:?} first",
                    b.len(),
                    String::from_utf8_lossy(&b[..b.len().min(40)])
                );
                *read = end;
            }
            Ok(PtyEvent::Closed) => return false,
            Err(_) => patience.tick(|| format!("{read} bytes came")),
        }
    }
    true
}

/// A pane whose program prints 10 MB as its spyc goes, five times over: each
/// next one shows its last lines, each once and in order.
#[test]
fn a_pane_replaced_as_its_program_prints_shows_the_last_lines_once() {
    let dir = short_dir();
    let place = place_in(dir.path(), built_jar());
    let socket = place.socket(TAB);
    let (file, began) = (dir.path().join("lines"), dir.path().join("began"));
    let last = 1_000_000;
    std::fs::write(&file, numbered(last as usize + 1, '\n')).unwrap();
    let program = dir.path().join("program.sh");
    let script = crate::test_programs::prints_a_file_for_each_line(&file, &began);
    crate::fork_lock::write_file(&program, script).unwrap();
    let command = format!("sh {}", program.display());
    let mut pane = pane_in(&place, &command, dir.path(), None);
    shows(&pane, "ready");
    for round in 1..=5 {
        let before = log_printed_and_base(&socket).0;
        pane.send_bytes(format!("r{round}\n").as_bytes()).unwrap();
        waited_for("the program to print a window", || {
            // A tab taken back types once a drain has its jar's word on the
            // kitty flags.
            pane.drain_output();
            log_printed_and_base(&socket).0 >= before + WINDOW
        });
        pane.host.sever_jar();
        drop(pane);
        pane = pane_in(&place, "echo again", dir.path(), Some(socket.clone()));
        assert!(pane.adopted(), "round {round}: the jar was taken back");
        shows(&pane, &format!("end-r{round}"));
        let text = screen(&pane);
        let numbers: Vec<u32> = text
            .lines()
            .filter_map(|l| l.trim_end().parse().ok())
            .collect();
        assert!(numbers.len() > 20, "round {round}: {text}");
        let first = last + 1 - u32::try_from(numbers.len()).unwrap();
        assert!(numbers.iter().copied().eq(first..=last), "{text}");
    }
    let asked = std::fs::read_to_string(&began).unwrap();
    assert_eq!(asked, "r1\nr2\nr3\nr4\nr5\n", "asked once each");
    pane.shutdown_reporting(END, || {});
}
