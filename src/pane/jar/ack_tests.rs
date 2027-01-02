//! What a tab acknowledges of its program's output (#1847): all of it,
//! wherever it stops, and where a tab taken back reads from.

use std::path::{Path, PathBuf};
use std::time::Duration;

use spyc_jar::client::Client;
use spyc_jar::proto::{self, Msg};

use super::fake::{FakeJar, Heard, WAIT, host_in_fake_jar};
use super::tests::{END, built_jar, new_spec, place_in, short_dir, spawn_spec};
use super::{Place, Spec, UPGRADE_WAIT, UpgradeAnswer, place, tokens};
use crate::pane::pty_host::{PtyEvent, PtyHost};
use crate::patience::Patience;

/// Wait until the tab has acknowledged up to `end`.
fn acks_to(jar: &FakeJar, end: usize) {
    let mut last = None;
    while last != Some(end as u64) {
        match jar.heard_for("an acknowledgement") {
            Heard::Frame(Msg::Ack { offset }) => last = Some(offset),
            Heard::Frame(_) => {}
            Heard::Closed => panic!("the connection closed after {last:?}"),
        }
    }
}

/// How long a read for output, or a look for an owner gone, waits before the
/// wait it is in looks at its bound.
pub(super) const POLL: Duration = Duration::from_millis(200);
pub(super) const NAME: &str = "0123456789abcdef";

/// A `spyc-jar` in `dir` started with a window of `window` bytes.
fn jar_with_window(dir: &Path, window: usize) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let jar = dir.join("window-jar");
    let script = format!(
        "#!/bin/sh\nexec '{}' \"$@\" --window {window}\n",
        built_jar().display()
    );
    crate::fork_lock::write_file(&jar, script).unwrap();
    std::fs::set_permissions(&jar, std::fs::Permissions::from_mode(0o755)).unwrap();
    jar
}

/// A host of `spec`'s tab, whose program prints as much as it is asked for.
pub(super) fn asked_host(spec: Spec, dir: &Path) -> PtyHost {
    let forget = crate::pane::earlier::Forget::default();
    let command = crate::test_programs::prints_as_many_as_asked();
    spawn_spec(spec, &forget, &command, dir).unwrap()
}

/// What `host` hands over next, until `enough` of it is in.
pub(super) fn read_until(host: &PtyHost, what: &str, enough: impl Fn(&[u8]) -> bool) {
    let rx = host.event_rx.as_ref().expect("the output");
    let mut patience = Patience::new(what);
    let mut got = Vec::new();
    while !enough(&got) {
        match rx.recv_timeout(POLL) {
            Ok(PtyEvent::Bytes(b)) => got.extend(b),
            Ok(PtyEvent::Closed) => panic!("{what}: the output ended after {}", got.len()),
            Err(_) => patience.tick(|| format!("{} bytes came", got.len())),
        }
    }
}

/// Ask `host`'s program for `n` bytes, and read them all.
pub(super) fn asks_for(host: &mut PtyHost, n: usize) {
    host.write_all(format!("{n}\n").as_bytes()).unwrap();
    read_until(host, &format!("{n} bytes"), |got| got.len() >= n);
}

/// A program that prints up to any byte of its jar's window, and waits to be
/// asked again, prints on once it is.
#[test]
fn a_flood_that_stops_at_any_byte_of_the_window_holds_no_program() {
    for window in [64 << 10, 1 << 20] {
        let dir = short_dir();
        let place = place_in(dir.path(), jar_with_window(dir.path(), window));
        let mut host = asked_host(new_spec(&place, NAME), dir.path());
        read_until(&host, "ready", |got| got.ends_with(b"ready\r\n"));
        let half = 32 << 10;
        for around in [2, half, window - half, window, window + half, 3 * window] {
            for n in [around - 1, around, around + 1] {
                asks_for(&mut host, n);
                asks_for(&mut host, 1);
            }
        }
        host.shutdown(END);
    }
}

/// The program printed exactly a window and waits for a key, and the owner
/// that read it all went before its answer came, as when the link to another
/// host drops. The next owner has nothing to replay, so nothing to answer:
/// unless it says where it reads from, a jar that then looks at its window, as
/// one does after an upgrade, never reads its program again.
#[test]
fn a_tab_taken_back_at_the_end_of_an_unanswered_window_prints_on_past_an_upgrade() {
    const WINDOW: usize = 1 << 20;
    let dir = short_dir();
    let place = place_in(dir.path(), built_jar());
    let host = asked_host(new_spec(&place, NAME), dir.path());
    read_until(&host, "ready", |got| got.ends_with(b"ready\r\n"));
    let socket = host.jar_socket().unwrap().to_path_buf();
    host.sever_jar();
    std::mem::forget(host);

    let end = unanswered_window(&place, &socket, WINDOW);
    let retake = Spec {
        adopt: Some(socket),
        retake: true,
        replay_from: Some(end),
        ..new_spec(&place, NAME)
    };
    let mut back = asked_host(retake, dir.path());
    let jar = back.jar_signals().unwrap();
    let answer = jar.upgrade(&built_jar(), UPGRADE_WAIT);
    assert!(
        matches!(answer, UpgradeAnswer::Upgraded(_)),
        "premise: {answer:?}"
    );
    asks_for(&mut back, 5);
    back.shutdown(END);
}

/// A bare owner of the jar at `socket`, once its last has gone, and where its
/// output ends.
pub(super) fn bare_owner(place: &Place, socket: &Path) -> (Client, u64) {
    let token = tokens::load(place, socket).expect("the jar's token");
    let mut patience = Patience::new("the jar to have no owner");
    loop {
        match place::connect_owner(&place.tokens, socket, WAIT, &token) {
            Ok((owner, Msg::Welcome { head, .. })) => return (owner, head),
            Ok((_, other)) => panic!("no welcome: {other:?}"),
            Err(e) => patience.tick(|| format!("{e:#}")),
        }
        std::thread::sleep(POLL);
    }
}

/// Own the jar at `socket`, have its program print `window` bytes, read them
/// all, acknowledge none of them and go. Where they end.
fn unanswered_window(place: &Place, socket: &Path, window: usize) -> u64 {
    let (mut owner, from) = bare_owner(place, socket);
    for msg in [
        Msg::Replay { from },
        Msg::Ack { offset: from },
        Msg::Input {
            bytes: format!("{window}\n").into_bytes(),
        },
    ] {
        owner.send(&msg).unwrap();
    }
    let all = from + window as u64;
    reads_to(&mut owner, all);
    all
}

/// Read what the jar sends `owner`, acknowledging none of it, up to the byte
/// `all`, where it ends. It pings as output comes and at each look that finds
/// nothing, as a spyc's connection does by itself: a jar lets go an owner that
/// says nothing for its deadline.
pub(super) fn reads_to(owner: &mut Client, all: u64) {
    let mut patience = Patience::new(format!("output to {all}"));
    let mut end = 0;
    while end < all {
        match owner.recv(POLL).unwrap() {
            Some(Msg::Output { offset, bytes }) => end = offset + bytes.len() as u64,
            // A pong is no reason for the next ping.
            Some(_) => continue,
            None => patience.tick(|| format!("it came to {end}")),
        }
        owner.send(&Msg::Ping { n: end }).unwrap();
    }
    assert_eq!(end, all, "it printed what it was asked for");
}

/// A stop in the output: what is sent before it, as it is cut, and where the
/// output then ends.
struct Stop {
    pieces: Vec<Vec<u8>>,
    end: usize,
}

/// Output cut anywhere, a frame's header included, with other frames between,
/// is acknowledged to its last byte each time it stops. The last of it is
/// answered a second or two after the answer before it, so the 300 stops are
/// shared out over connections that wait side by side.
#[test]
fn output_that_stops_anywhere_is_acknowledged_to_its_end() {
    const CONNECTIONS: usize = 30;
    const STOPS_ON_EACH: usize = 10;
    // Any numbers do, the same each run.
    let mut seed = 2834_u64;
    let mut any = move |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        usize::try_from(seed >> 33).unwrap() % below
    };
    let mut connections = Vec::new();
    for _ in 0..CONNECTIONS {
        // After the one byte that takes the answer a connection gives at once.
        let mut end = 1;
        let mut stops = Vec::new();
        for _ in 0..STOPS_ON_EACH {
            let mut wire = Vec::new();
            for _ in 0..=any(12) {
                let most = if any(4) == 0 { 70_000 } else { 200 };
                let len = 1 + any(most);
                wire.extend(proto::encode(&Msg::Output {
                    offset: end as u64,
                    bytes: vec![b'x'; len],
                }));
                end += len;
                if any(3) == 0 {
                    wire.extend(proto::encode(&Msg::Foreground { pgid: 7 }));
                }
            }
            let mut pieces = Vec::new();
            let mut left = wire.as_slice();
            while !left.is_empty() {
                let (now, later) = left.split_at((1 + any(20_000)).min(left.len()));
                pieces.push(now.to_vec());
                left = later;
            }
            stops.push(Stop { pieces, end });
        }
        connections.push((host_in_fake_jar(std::process::id()), stops));
    }
    std::thread::scope(|s| {
        for ((mut jar, mut host), stops) in connections {
            let output = host.event_rx.take().expect("the output");
            std::thread::spawn(move || while output.recv().is_ok() {});
            s.spawn(move || {
                let _host = host;
                jar.send_raw(&proto::encode(&Msg::Output {
                    offset: 0,
                    bytes: vec![b'x'],
                }));
                acks_to(&jar, 1);
                for stop in stops {
                    for piece in &stop.pieces {
                        jar.send_raw(piece);
                    }
                    acks_to(&jar, stop.end);
                }
            });
        }
    });
}
