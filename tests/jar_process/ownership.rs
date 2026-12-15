//! The jar's ownership timers, each asked what a starved but live peer sees
//! when it fires: an owner that is slow but there keeps its lease, and a jar
//! waiting for its first owner waits without spending the machine's time.
//! Slowness is injected (a client that pauses mid-frame or stops reading,
//! while it pings), never measured.

use std::time::{Duration, Instant};

use spyc_jar::proto::{self, Msg, Role};

use super::*;

/// A jar holding its program for its first owner, with a finite linger,
/// waits past the first-owner grace without spinning, and the owner that
/// comes inside its start wait is still given the program.
#[test]
fn a_jar_holding_its_program_for_a_first_owner_waits_idle_past_the_grace() {
    let mut jar = Jar::holding(30000, &["--linger-ownerless-ms", "0"], &["/bin/cat"]);
    eventually("the jar's socket", || jar.socket.exists());
    // Past the jar's ten-second first-owner grace, inside its start wait.
    std::thread::sleep(Duration::from_secs(13));
    let spent = cpu_seconds(jar.process.id());
    assert!(
        spent < 1.0,
        "a jar waiting for its first owner spent {spent} s of CPU in 13 s"
    );
    let (_owner, welcome) = jar.welcome(Role::Owner);
    let Msg::Welcome { child_pid, .. } = welcome else {
        panic!("{welcome:?}");
    };
    assert_ne!(
        child_pid, 0,
        "the owner inside the start wait gets the program"
    );
}

/// R21: a lease ends when its connection drops or its owner misses the
/// liveness deadline. An owner that pings on time but has stopped reading
/// (its spyc's pane is busy) keeps the lease, its program paced meanwhile,
/// and reads on with nothing lost.
#[test]
fn an_owner_that_pings_keeps_its_lease_while_it_stops_reading() {
    let deadline = Duration::from_millis(1000);
    let mut jar = Jar::start(
        &["--deadline-ms", "1000"],
        &sh(&test_programs::counts_flat_out()),
    );
    let owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let (mut rx, tx) = owner.split();
    // Four deadlines of pings and no reads: far more is printed meanwhile
    // than the flow-control window and the socket hold.
    let until = Instant::now() + deadline * 4;
    let mut n = 0;
    while Instant::now() < until {
        n += 1;
        tx.send(&Msg::Ping { n }).unwrap_or_else(|e| {
            panic!("the jar ended a live owner's connection while it pinged: {e}")
        });
        std::thread::sleep(deadline / 5);
    }
    let mut seen = Seen::default();
    let mut patience = Patience::new("more of the program's count");
    while counts(&seen).last().is_none_or(|n| *n < 50_000) {
        patience.tick(|| format!("nothing new; saw {} bytes", seen.text.len()));
        let msg = rx.recv(Duration::from_millis(200));
        if matches!(msg, Ok(Some(_))) {
            patience.heard();
        }
        let msg = msg.unwrap_or_else(|e| {
            panic!(
                "the jar ended a live owner's connection after {} bytes: {e:#}",
                seen.text.len()
            )
        });
        if let Some(msg) = msg {
            seen.take(msg);
            if let Some(next) = seen.next_offset {
                tx.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
    }
    assert_eq!(seen.first_offset, Some(0), "the stream starts at the start");
    assert_unbroken(&seen);
}

/// #1789: any whole frame keeps an owner's lease, a kind the jar doesn't
/// know included, ancillary or critical: its sender is there, and a newer
/// owner may send kinds this jar never learned. Two owners send one kind
/// each, and a third pings, each to its own jar with a 5 s deadline, all in
/// step, for two of those deadlines at least: a fourth jar says when, by
/// cutting its own silent owner at twice theirs. The owners sending unknown
/// kinds keep their leases as the one that pings keeps its own. A test
/// stalled past the deadline cuts all three alike, which proves nothing, and
/// the round is run again.
#[test]
fn an_owner_sending_kinds_the_jar_doesnt_know_keeps_its_lease() {
    let mut patience =
        Patience::new("a round of unknown kinds that no stall of the test's cut short");
    let kept = loop {
        if let Some(kept) = unknown_kinds_beside_a_ping() {
            break kept;
        }
        patience.tick(|| "the owner that pings lost its lease too: the test stalled".into());
    };
    for (kept, kind) in kept.iter().zip(["ancillary", "critical"]) {
        assert!(
            kept,
            "the jar ended the lease of an owner sending {kind} frames of a kind it doesn't know, \
             while an owner pinging in step kept its own"
        );
    }
}

/// One round of [`an_owner_sending_kinds_the_jar_doesnt_know_keeps_its_lease`]:
/// whether the owners sending ancillary and critical frames of unknown kinds
/// kept their leases, or `None` when the owner that pings lost its own.
fn unknown_kinds_beside_a_ping() -> Option<[bool; 2]> {
    let start = || Jar::start(&["--deadline-ms", "5000"], &["/bin/cat"]);
    let mut jars = [start(), start(), start()];
    let mut counter = Jar::start(&["--deadline-ms", "10000"], &["/bin/cat"]);
    let mut owners = jars.each_mut().map(|jar| jar.connect(Role::Owner));
    let mut silent = counter.connect(Role::Owner);
    let frames = [
        unknown_frame(false),
        unknown_frame(true),
        proto::encode(&Msg::Ping { n: 0 }),
    ];
    let mut sent = [true; 3];
    let mut patience = Patience::new("the fourth jar to cut its silent owner");
    // The silent owner's reads pace the frames, and end as its jar cuts it.
    while silent.recv(Duration::from_millis(200)).is_ok() {
        patience.tick(String::new);
        for ((owner, frame), sent) in owners.iter().zip(&frames).zip(&mut sent) {
            *sent &= owner.send_raw(frame).is_ok();
        }
    }
    let mut kept = owners
        .iter_mut()
        .zip(sent)
        .zip(1..)
        .map(|((owner, sent), n)| sent && answers_ping(owner, n));
    let (ancillary, critical, pinged) = (kept.next()?, kept.next()?, kept.next()?);
    pinged.then_some([ancillary, critical])
}

/// #1789's frame keeps an owner's lease alone: a lookup sent frames that
/// aren't its question, of a kind the jar doesn't know, ancillary or
/// critical, or one a lookup may not send, is still closed unasked at its
/// deadline (`JAR_PROTOCOL.md`: a lookup's one question, "closed unasked
/// after 5 seconds").
#[test]
fn a_lookup_sent_what_isnt_its_question_is_closed_at_its_deadline() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let frames = [
        unknown_frame(false),
        unknown_frame(true),
        spyc_jar::proto::encode(&Msg::Ack { offset: 0 }),
    ];
    for frame in &frames {
        let mut lookup = jar.connect(Role::Lookup);
        let mut patience = Patience::new("the jar to close a lookup that never asks");
        while lookup.send_raw(frame).is_ok() && lookup.recv(Duration::from_secs(1)).is_ok() {
            patience.tick(|| format!("the lookup sent {frame:?} is still open"));
        }
    }
}

/// The refuter on #1789: a lookup's 5 s bound its answers too. One that
/// sends frames the jar answers and never takes the answers is closed at its
/// deadline, whatever its answers are doing: before a lookup welcomed after
/// it is.
#[test]
fn a_lookup_that_wont_take_its_answers_is_closed_at_its_deadline() {
    let jar = Jar::start(&[], &["/bin/cat"]);
    assert!(
        !a_lookup_that_wont_read_outlives_a_later_one(&jar.socket),
        "a lookup that won't take its answers outlived one the jar welcomed after it"
    );
}

/// The refuter on #1789, round 4: a lookup's 5 s bound its answer however
/// slowly it is taken. A description too big for the socket, read 32 KiB a
/// second, is cut at the lookup's deadline: the jar has shut it by the time
/// it closes, unasked, a lookup it welcomed later. A jar that gives each of
/// the answer's writes what is left of the 5 s anew writes it for half a
/// minute.
#[test]
fn a_lookup_that_takes_its_answer_slowly_is_closed_at_its_deadline() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let value = "x".repeat(64 << 10);
    for i in 0..15 {
        owner
            .send(&Msg::SetInfo {
                key: format!("key-{i}"),
                value: value.clone(),
            })
            .expect("set a pair");
    }
    owner.send(&Msg::Ping { n: 1 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 1 }));
    let slow = raw_lookup(&jar.socket);
    (&slow)
        .write_all(&proto::encode(&Msg::Describe))
        .expect("the question");
    let control = raw_lookup(&jar.socket);
    let shut = std::thread::scope(|s| {
        s.spawn(|| {
            let mut chunk = vec![0u8; 32 << 10];
            while matches!((&slow).read(&mut chunk), Ok(n) if n > 0) {
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        let closed = (&control).read(&mut [0u8; 1]);
        assert!(
            matches!(closed, Ok(0)),
            "premise: the jar closes the later lookup unasked: {closed:?}"
        );
        let shut = shut_by_the_jar(&slow);
        let _ = slow.shutdown(std::net::Shutdown::Both);
        shut
    });
    assert!(
        shut,
        "a lookup taking its answer slowly outlived one the jar welcomed after it"
    );
}

/// A lookup whose 5 s run out while the jar works on its answer is sent
/// nothing: with no time left, the jar closes it without writing.
#[test]
fn a_lookup_out_of_time_as_its_answer_is_ready_is_sent_nothing() {
    let pause = super::pause_points::Pause::new(&["lookup-asked"]);
    let jar = Jar::start_env(&pause.env(), &[], &["/bin/cat"]);
    let sent = sent_a_lookup_out_of_time(&jar.socket, &pause, "lookup-asked");
    assert!(
        sent.is_empty(),
        "a lookup out of time was sent its answer: {sent:?}"
    );
}

/// A lookup's question is whole within 5 s of its welcome: one begun inside
/// them and trickled past them is not answered. Begun 3 s on, a byte every
/// 600 ms, it is whole about 6 s on, where a frame's own 5 s from its start
/// would run to 8.
#[test]
fn a_lookup_whose_question_trickles_past_its_deadline_is_closed() {
    let jar = Jar::start(&[], &["/bin/cat"]);
    let raw = raw_lookup(&jar.socket);
    std::thread::sleep(Duration::from_secs(3));
    for b in proto::encode(&Msg::Describe) {
        if (&raw).write_all(&[b]).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(600));
    }
    let answer = proto::read_msg(&mut &raw);
    assert!(
        !matches!(answer, Ok(Some(Msg::Description { .. }))),
        "a lookup's question whole only past its 5 s was answered"
    );
}

/// A lookup's `hello` is whole within 5 s of its connection: one sent a byte
/// at a time, whole only past them, is closed unwelcomed, as a held jar's is.
#[test]
fn a_lookup_is_closed_though_its_hello_trickles() {
    let jar = Jar::start(&[], &["/bin/cat"]);
    let raw = UnixStream::connect(&jar.socket).expect("connect");
    raw.set_read_timeout(Some(SETTLE_GUARD)).expect("timeout");
    trickled(&raw, &LOOKUP_HELLO, Duration::from_secs(1));
    let answer = proto::read_msg(&mut &raw);
    assert!(
        !matches!(answer, Ok(Some(Msg::Welcome { .. }))),
        "a jar welcomed a hello whole only past its 5 s"
    );
}

/// An owner paused partway through a frame (a large paste or snapshot, its
/// spyc stopped or starved) is waited for as long as its liveness deadline,
/// not cut sooner by the frame deadline that bounds a tokenless trickle.
#[test]
fn an_owner_paused_mid_frame_inside_its_deadline_keeps_its_lease() {
    let mut jar = Jar::start(&["--deadline-ms", "10000"], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut line = vec![b'a'; 512];
    line.extend(b" paused-mid-frame\n");
    let frame = proto::encode(&Msg::Input { bytes: line });
    let (first, rest) = frame.split_at(frame.len() / 2);
    owner.send_raw(first).expect("the frame's first half");
    // Past the five-second frame deadline, inside the ten-second lease.
    std::thread::sleep(Duration::from_secs(7));
    owner.send_raw(rest).expect("the rest of the frame");
    let seen = read_until(&mut owner, true, |s| s.contains("paused-mid-frame"));
    assert!(seen.contains("paused-mid-frame"));
}

/// R21: an owner that begins a frame and stops past its deadline loses its
/// lease, and the jar says it went silent: a frame begun is no word from it.
/// That its 1 s deadline has passed is a fact a lookup reports: the jar
/// closes, unasked, one it welcomed after the owner stopped, at its 5 s.
#[test]
fn an_owner_that_stops_mid_frame_past_its_deadline_loses_its_lease() {
    let mut jar = Jar::start(&["--deadline-ms", "1000"], &["/bin/cat"]);
    let owner = jar.connect(Role::Owner);
    let frame = proto::encode(&Msg::Input {
        bytes: b"never-whole\n".to_vec(),
    });
    owner
        .send_raw(&frame[..frame.len() / 2])
        .expect("the frame's first half");
    let control = raw_lookup(&jar.socket);
    let closed = (&control).read(&mut [0u8; 1]);
    assert!(
        matches!(closed, Ok(0)),
        "premise: the jar closes the lookup unasked: {closed:?}"
    );
    assert_ne!(
        described(&jar, "owner"),
        "connected",
        "an owner stopped mid-frame past its deadline still holds the jar"
    );
    assert_eq!(
        described(&jar, spyc_jar::state::OWNER_LEFT),
        spyc_jar::state::OwnerLeft::Silent.word(),
        "the jar says the owner went silent"
    );
    drop(owner);
}

/// A jar in any idle state spends next to no CPU: waiting for its first
/// owner past the first-owner grace, ownerless with no linger, ownerless
/// within a finite linger, and holding an exit nobody has collected.
#[test]
fn a_jar_sits_idle_in_every_idle_state() {
    let waiting = Jar::holding(60000, &["--linger-ownerless-ms", "0"], &["/bin/cat"]);
    let mut ownerless = Jar::start(&[], &["/bin/sleep", "120"]);
    drop(ownerless.connect(Role::Owner));
    let mut lingering = Jar::start(&["--linger-ownerless-ms", "60000"], &["/bin/sleep", "120"]);
    drop(lingering.connect(Role::Owner));
    let mut exited = Jar::start(&["--linger-ms", "60000"], &["/bin/sh", "-c", "exit 3"]);
    {
        let mut owner = exited.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).expect("replay");
        // Seen, and never collected.
        recv_matching(&mut owner, |m| matches!(m, Msg::Exited { .. }));
    }
    eventually("every jar's socket", || waiting.socket.exists());
    let jars = [
        ("waiting for its first owner", &waiting),
        ("ownerless", &ownerless),
        ("lingering", &lingering),
        ("holding an exit", &exited),
    ];
    let before: Vec<f64> = jars
        .iter()
        .map(|(_, j)| cpu_seconds(j.process.id()))
        .collect();
    // The window ends past the waiting jar's ten-second first-owner grace.
    std::thread::sleep(Duration::from_secs(12));
    for ((state, jar), at) in jars.iter().zip(before) {
        assert!(
            jar.process.id() > 0 && running(jar.process.id()),
            "premise: the jar {state} still runs"
        );
        let spent = cpu_seconds(jar.process.id()) - at;
        assert!(spent < 0.5, "a jar {state} spent {spent} s of CPU in 12 s");
    }
}

/// An owner paused mid-frame keeps the jar's reader from a safe point, so an
/// upgrade asked meanwhile is busy (reason 5), never cut short or failed; once
/// the frame is whole, the next upgrade goes through.
///
/// The owner goes mid-frame once the new binary's first run is done
/// (`upgrade-validated`, as the jar is about to park): that first run is
/// served unparked and can take a loaded machine more than the owner's
/// ten-second lease, and an owner silent mid-frame that long is let go, after
/// which nothing holds the upgrade back (issue #1470). The upgrade is let go
/// once the jar's reader has read part of the frame and waits for the rest
/// (`frame-waits`): bytes still in the socket are no frame begun, and an
/// upgrade carries them whole.
#[test]
fn an_owner_paused_mid_frame_makes_an_upgrade_busy() {
    let pause = Pause::new(&["upgrade-validated", "frame-waits"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let frame = proto::encode(&Msg::Input {
        bytes: b"whole-at-last\n".to_vec(),
    });
    let (first, rest) = frame.split_at(frame.len() / 2);
    let mut reader = jar.connect(Role::Reader);
    let next = next_binary(jar.dir.path());
    let ask = |reader: &mut spyc_jar::client::Client| {
        reader
            .send(&Msg::Upgrade {
                binary: next.display().to_string(),
            })
            .expect("upgrade");
    };
    let answer = |reader: &mut spyc_jar::client::Client, wait: Duration| {
        recv_matching_within(reader, wait, |m| {
            matches!(m, Msg::Refused { .. } | Msg::Upgraded { .. })
        })
    };
    ask(&mut reader);
    // One bound for the pause and the answer, the jar's own for an upgrade:
    // the first run, which may take most of it on a loaded machine, comes
    // before the pause.
    let until = Instant::now() + UPGRADE_AT_MOST;
    // The owner pings meanwhile, as spyc's does, so however long the first
    // run takes it keeps its lease.
    let at = std::thread::scope(|s| {
        let waiting = s.spawn(|| pause.reached_within("upgrade-validated", UPGRADE_AT_MOST));
        let mut n = 0;
        while !waiting.is_finished() {
            n += 1;
            owner.send(&Msg::Ping { n }).expect("ping");
            let _ = owner.recv(Duration::from_millis(500));
        }
        waiting.join().expect("the wait for the pause")
    });
    owner.send_raw(first).expect("the frame's first half");
    let mid = pause.reached_within(
        "frame-waits",
        until.saturating_duration_since(Instant::now()),
    );
    drop(mid);
    drop(at);
    let answered = answer(&mut reader, until.saturating_duration_since(Instant::now()));
    assert!(
        matches!(
            &answered,
            Msg::Refused { reason, why }
                if *reason == spyc_jar::proto::reason::UPGRADE_BUSY && why.contains("safe point")
        ),
        "an owner mid-frame makes the upgrade busy, its reader short of a safe point: {answered:?}"
    );
    owner.send_raw(rest).expect("the rest of the frame");
    let seen = read_until(&mut owner, true, |s| s.contains("whole-at-last"));
    assert!(seen.contains("whole-at-last"), "the owner's lease held");
    ask(&mut reader);
    let answered = answer(&mut reader, UPGRADE_AT_MOST);
    assert!(
        matches!(answered, Msg::Upgraded { .. }),
        "with the frame whole, the upgrade goes through: {answered:?}"
    );
}
