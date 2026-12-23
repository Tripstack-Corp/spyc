//! A new image that can't resume contains it (`JAR_UPGRADE_BRIEF.md` → "4.
//! The new image's parts"): it holds the program it was handed, keeps its
//! PTY drained and its connections answered, and ends the holder at once.
//! `SPYC_JAR_RESUME_FAULT` makes a debug build's resume fail as asked.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use spyc_jar::client::Client;
use spyc_jar::proto::{Msg, Role, reason};

use super::upgrade::{UpgradeEnd, jar_script, upgrade_wait};
use super::*;

/// A jar whose upgrade went to a new image that couldn't resume.
struct Held {
    jar: Jar,
    owner: Client,
    /// What the upgrade's requester heard.
    answer: Option<Msg>,
    /// The holder's pid.
    holder: u32,
    /// The program's rounds, and the file that stops it.
    rounds: PathBuf,
    stop: PathBuf,
    _marks: tempfile::TempDir,
}

/// The rounds the program has printed so far.
fn rounds(path: &Path) -> u64 {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// Upgrade a jar to its own binary, resumed with `SPYC_JAR_RESUME_FAULT` set
/// to `fault`. Its program (`test_programs::floods_until`) prints as fast
/// as the PTY takes it, counting its rounds, until a stop file appears: a
/// PTY nobody reads holds a few hundred of its rounds at most. It ignores
/// `SIGHUP`, so only a kill, or its terminal's end, ends it early.
fn held_by(fault: &str) -> Held {
    held_by_env(fault, &[])
}

/// [`held_by`], the jar started with `env` added, which its new image
/// inherits.
fn held_by_env(fault: &str, env: &[(&str, &Path)]) -> Held {
    let marks = tempfile::tempdir().expect("tempdir");
    let rounds_at = marks.path().join("rounds");
    let stop = marks.path().join("stop");
    let program = test_programs::floods_until(&stop, &rounds_at);
    let mut jar = Jar::start_env(env, &[], &sh(&program));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| s.text.len() >= 4096);
    let holder_pid = jar.dir.path().join("holder.pid");
    let dir = jar.dir.path().display().to_string();
    // Each start of the script leaves a file named for its subcommand and
    // pid, first thing: its time says when it ran.
    let faulty = jar_script(
        jar.dir.path(),
        "jar-faulty",
        &format!(
            "hold-handover) : > {dir}/ran-hold-handover-$$; echo $$ > {};;\n\
             validate-handover) : > {dir}/ran-validate-handover-$$;;\n\
             resume-handover) export SPYC_JAR_RESUME_FAULT={fault};;",
            holder_pid.display()
        ),
    );
    // Busy is the jar's "ask again": on a loaded machine its owner's writer
    // may not reach a safe point in time, the program printing flat out. It
    // is asked again while busy, all of it within the one upgrade's bound.
    let frames_before = seen.frames.len();
    let bytes_before = seen.text.len();
    let until = Instant::now() + UPGRADE_AT_MOST;
    let mut answer;
    let mut frames = 0;
    let mut asks = Vec::new();
    loop {
        let left = until.saturating_duration_since(Instant::now());
        // Each ask leaves a file too, so its time and the script's starts are
        // read from one clock, the file system's.
        let mark = jar.dir.path().join(format!("asked-{:03}", asks.len() + 1));
        std::fs::File::create(&mark).expect("an ask's mark");
        let wait = upgrade_wait(&mut owner, &mut seen, &faulty, left);
        frames += wait.frames;
        answer = wait.answer;
        asks.push(format!(
            "waited {:?} of {left:?}, ended {}: {answer:?}",
            wait.took,
            ending(&wait.end)
        ));
        let is_busy = matches!(
            &answer,
            Some(Msg::Refused {
                reason: reason::UPGRADE_BUSY,
                ..
            })
        );
        if !is_busy || holder_pid.exists() || Instant::now() >= until {
            break;
        }
    }
    let read = std::fs::read_to_string(&holder_pid);
    let holder = read
        .as_ref()
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or_else(|| {
            let marks = Marks::read(jar.dir.path());
            panic!(
                "the holder never ran; the upgrade: {answer:?}. {} asks (UPGRADE_AT_MOST \
                 {UPGRADE_AT_MOST:?}), each as it went: {:#?}; the script first ran {}; its \
                 starts and the asks, by time since the first ask: {:#?}. The test read \
                 {frames} frames while waiting, after {bytes_before} output bytes and \
                 {frames_before} other frames, and {} output bytes in all; holder.pid: {read:?}",
                asks.len(),
                bounded(&marks.asks(&asks)),
                marks.first_start(),
                bounded(&marks.lines()),
                seen.text.len(),
            )
        });
    Held {
        jar,
        owner,
        answer,
        holder,
        rounds: rounds_at,
        stop,
        _marks: marks,
    }
}

/// `lines`, its middle left out past 20: an ask answered busy at once is
/// asked again at once, as often as the bound allows.
fn bounded(lines: &[String]) -> Vec<String> {
    if lines.len() <= 20 {
        return lines.to_vec();
    }
    let mut kept = lines[..10].to_vec();
    kept.push(format!("... {} more ...", lines.len() - 20));
    kept.extend_from_slice(&lines[lines.len() - 10..]);
    kept
}

/// How an upgrade's wait ended, in words.
fn ending(end: &UpgradeEnd) -> String {
    match end {
        UpgradeEnd::Answered => "with an answer".to_string(),
        UpgradeEnd::TimedOut => "timed out".to_string(),
        UpgradeEnd::Failed { kind, error } => {
            format!("with the connection's error, kind {kind:?}: {error}")
        }
    }
}

/// The marks a held jar's setup left in its directory, oldest first: an
/// `asked-NNN` file for each ask and a `ran-*` file for each start of the
/// script, each at its time since the first ask.
struct Marks(Vec<(Duration, String)>);

impl Marks {
    fn read(dir: &Path) -> Self {
        let mut marks: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if !(name.starts_with("ran-") || name.starts_with("asked-")) {
                    return None;
                }
                Some((e.metadata().ok()?.modified().ok()?, name))
            })
            .collect();
        marks.sort();
        let first = marks
            .iter()
            .find(|(_, name)| name == "asked-001")
            .map(|(at, _)| *at);
        Self(
            marks
                .into_iter()
                .map(|(at, name)| {
                    let after = first
                        .and_then(|f| at.duration_since(f).ok())
                        .unwrap_or_default();
                    (after, name)
                })
                .collect(),
        )
    }

    /// Each ask's line, after its time.
    fn asks(&self, asks: &[String]) -> Vec<String> {
        asks.iter()
            .enumerate()
            .map(|(i, line)| {
                let name = format!("asked-{:03}", i + 1);
                match self.0.iter().find(|(_, n)| *n == name) {
                    Some((at, _)) => format!("asked at {at:?}, {line}"),
                    None => format!("asked at an unknown time, {line}"),
                }
            })
            .collect()
    }

    /// When the script first ran, in words.
    fn first_start(&self) -> String {
        self.0
            .iter()
            .find(|(_, n)| n.starts_with("ran-"))
            .map_or_else(
                || "never".to_string(),
                |(at, n)| format!("{at:?} after the first ask ({n})"),
            )
    }

    fn lines(&self) -> Vec<String> {
        self.0
            .iter()
            .map(|(at, name)| format!("{at:?}: {name}"))
            .collect()
    }
}

fn assert_failed(h: &Held, what: &str) {
    assert!(
        matches!(
            h.answer,
            Some(Msg::Refused {
                reason: reason::UPGRADE_FAILED,
                ..
            })
        ),
        "{what}: the requester hears the upgrade failed (reason 7): {:?}",
        h.answer
    );
}

/// What a held jar does: the holder goes at once, the program prints on past
/// anything a PTY buffers, and every connection is answered, the requester's
/// and new ones alike.
fn assert_held(h: &mut Held, what: &str) {
    assert_holder_gone(h, what);
    assert_holding(h, what);
}

/// The holder goes at once.
fn assert_holder_gone(h: &Held, what: &str) {
    assert_failed(h, what);
    let mut patience = Patience::new("the holder to go");
    while running(h.holder) && !patience.over() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !running(h.holder),
        "{what}: the holder outlived the failed resume"
    );
}

/// The program prints on past anything a PTY buffers, and every connection
/// is answered, the requester's and new ones alike.
fn assert_holding(h: &mut Held, what: &str) {
    assert_failed(h, what);
    let from = rounds(&h.rounds);
    while_it_grows(
        &format!("{what}: the program printing on"),
        || rounds(&h.rounds),
        |n| n >= from + 2000,
    );
    h.owner.send(&Msg::Ping { n: 9 }).expect("ping");
    recv_matching(&mut h.owner, |m| matches!(m, Msg::Pong { n: 9 }));
    h.owner
        .send(&Msg::Input {
            bytes: b"x".to_vec(),
        })
        .expect("input");
    recv_matching(&mut h.owner, |m| {
        matches!(
            m,
            Msg::Refused {
                reason: reason::UPGRADE_FAILED,
                ..
            }
        )
    });
    let fields = describe_within(&h.jar.socket)
        .unwrap_or_else(|e| panic!("{what}: a lookup isn't answered: {e}"));
    assert!(
        !field(&fields, "held").is_empty(),
        "{what}: the description says the jar is held: {fields:?}"
    );
    assert_eq!(
        refusal(try_connect(&h.jar, Role::Reader, TOKEN)),
        reason::UPGRADE_FAILED,
        "{what}: a new reader is told why it can't read"
    );
    assert!(
        h.jar.process.try_wait().expect("try_wait").is_none(),
        "{what}: the jar lives"
    );
}

/// The holder has nothing left to do once the new image has its sockets,
/// whether or not the blob came: it goes at once, not after its 30 seconds.
#[test]
fn a_new_image_that_never_reads_the_blob_holds_the_program() {
    let mut h = held_by("blob");
    assert_held(&mut h, "an unread blob");
}

/// Review finding A5 (#1426): a new image that fails before it has read
/// the handover's head, its descriptors already come, holds them rather than
/// exit and take the program with it. Not knowing the holder, it can't end
/// it at once.
#[test]
fn a_new_image_that_cant_read_the_handovers_head_holds_the_program() {
    let mut h = held_by("head");
    assert_holding(&mut h, "an unread head");
}

#[test]
fn a_new_image_that_cant_decode_the_blob_holds_the_program() {
    let mut h = held_by("error");
    assert_held(&mut h, "a decoding error");
}

#[test]
fn a_new_image_that_panics_as_it_starts_holds_the_program() {
    let mut h = held_by("panic");
    assert_held(&mut h, "a panic");
}

/// #1722: a held jar's description carries `program_pid`, as every
/// lookup's must ("What freezes for good"), so a jar held after a failed
/// resume, its token lost, can still be found and its program ended. It
/// knows the program without the blob, here never read: the program leads
/// the session its PTY belongs to. A connection that crossed is answered
/// the same.
#[test]
fn a_held_jar_describes_its_program() {
    let mut h = held_by("blob");
    assert_failed(&h, "held");
    let program = h.jar.program.expect("the program's pid").to_string();
    let fields = describe_within(&h.jar.socket).expect("a lookup is answered");
    assert_eq!(
        field(&fields, "program_pid"),
        program,
        "a lookup: {fields:?}"
    );
    h.owner.send(&Msg::Describe).expect("describe");
    let Msg::Description { fields } =
        recv_matching(&mut h.owner, |m| matches!(m, Msg::Description { .. }))
    else {
        unreachable!("a description");
    };
    assert_eq!(
        field(&fields, "program_pid"),
        program,
        "a crossed connection: {fields:?}"
    );
}

/// #1788: a held jar's lookup keeps the frame rule, as a connection that
/// crossed does: before its one question, a kind the jar doesn't know is
/// skipped if ancillary and answered `unsupported` if critical, and the
/// question is answered after either.
#[test]
fn a_held_jars_lookup_keeps_the_frame_rule() {
    let mut h = held_by("error");
    assert_failed(&h, "held");
    let mut skipped = h.jar.connect(Role::Lookup);
    skipped
        .send_raw(&unknown_frame(false))
        .expect("an ancillary frame");
    skipped.send(&Msg::Describe).expect("describe");
    recv_matching(&mut skipped, |m| matches!(m, Msg::Description { .. }));
    let mut refused = h.jar.connect(Role::Lookup);
    refused
        .send_raw(&unknown_frame(true))
        .expect("a critical frame");
    let answer = recv_matching(&mut refused, |_| true);
    assert_eq!(answer, Msg::Unsupported { kind: 250 }, "a critical kind");
    refused.send(&Msg::Describe).expect("describe");
    recv_matching(&mut refused, |m| matches!(m, Msg::Description { .. }));
}

/// The refuter on #1788: a held jar's lookup is closed unasked once its
/// welcome is 5 s old, as `JAR_PROTOCOL.md` says, however many frames it
/// is sent that aren't its question.
#[test]
fn a_held_jars_lookup_is_closed_however_long_it_sends_what_isnt_its_question() {
    let mut h = held_by("error");
    assert_failed(&h, "held");
    let mut lookup = h.jar.connect(Role::Lookup);
    let mut patience = Patience::new("the held jar to close a lookup that never asks");
    while lookup.send_raw(&unknown_frame(false)).is_ok()
        && lookup.recv(Duration::from_millis(500)).is_ok()
    {
        patience.tick(|| "the lookup is still open".into());
    }
}

/// The refuter on #1789: a held jar's lookup that sends frames the jar
/// answers and never takes the answers is closed at its deadline, whatever
/// its answers are doing: before a lookup welcomed after it is.
#[test]
fn a_held_jars_lookup_that_wont_take_its_answers_is_closed_at_its_deadline() {
    let h = held_by("error");
    assert_failed(&h, "held");
    assert!(
        !a_lookup_that_wont_read_outlives_a_later_one(&h.jar.socket),
        "a held jar's lookup that won't take its answers outlived one welcomed after it"
    );
}

/// A held jar's lookup whose 5 s run out while the jar works on its answer
/// is sent nothing: with no time left, the jar closes it without writing.
#[test]
fn a_held_jars_lookup_out_of_time_as_its_answer_is_ready_is_sent_nothing() {
    let pause = super::pause_points::Pause::new(&["held-lookup-asked"]);
    let h = held_by_env("error", &pause.env());
    assert_failed(&h, "held");
    let sent = sent_a_lookup_out_of_time(&h.jar.socket, &pause, "held-lookup-asked");
    assert!(
        sent.is_empty(),
        "a held jar's lookup out of time was sent its answer: {sent:?}"
    );
}

/// The refuter on #1788, a question that trickles: a held jar's lookup is
/// closed unasked once its welcome is 5 s old, though its question comes a
/// byte at a time, each well inside the wait, and is whole only past it.
#[test]
fn a_held_jars_lookup_is_closed_though_its_question_trickles() {
    let h = held_by("error");
    assert_failed(&h, "held");
    let raw = raw_lookup(&h.jar.socket);
    trickled(
        &raw,
        &spyc_jar::proto::encode(&Msg::Describe),
        Duration::from_secs(2),
    );
    let answer = spyc_jar::proto::read_msg(&mut &raw);
    assert!(
        !matches!(answer, Ok(Some(Msg::Description { .. }))),
        "a held jar answered a lookup's question whole only past its 5 s"
    );
}

/// A held jar's lookup that sends its `hello` a byte at a time, whole only
/// past the lookup's 5 s, is closed unwelcomed.
#[test]
fn a_held_jars_lookup_is_closed_though_its_hello_trickles() {
    let h = held_by("error");
    assert_failed(&h, "held");
    let raw = UnixStream::connect(&h.jar.socket).expect("connect");
    raw.set_read_timeout(Some(SETTLE_GUARD)).expect("timeout");
    trickled(&raw, &LOOKUP_HELLO, Duration::from_secs(1));
    let answer = spyc_jar::proto::read_msg(&mut &raw);
    assert!(
        !matches!(answer, Ok(Some(Msg::Welcome { .. }))),
        "a held jar welcomed a hello whole only past its 5 s"
    );
}

/// A held jar has nothing left to keep once its program ends: it goes, and
/// takes its socket with it.
#[test]
fn a_held_jar_ends_with_its_program() {
    let mut h = held_by("error");
    assert_failed(&h, "held");
    std::fs::write(&h.stop, "").expect("stop the program");
    assert!(h.jar.ended(), "the held jar outlived its program");
    assert!(!h.jar.socket.exists(), "the held jar left its socket");
}

/// #1792: a held jar's record says how its program ended, as a running
/// jar's does.
#[test]
fn a_held_jar_records_how_its_program_ended() {
    let mut h = held_by("error");
    assert_failed(&h, "held");
    std::fs::write(&h.stop, "").expect("stop the program");
    assert!(h.jar.ended(), "the held jar outlived its program");
    let record = spyc_jar::record::path(&h.jar.socket);
    let text = std::fs::read_to_string(&record).unwrap_or_else(|e| format!("({e})"));
    assert!(
        text.contains("its program, pid") && text.contains("exited with code 0"),
        "the record doesn't say how the program ended: {text:?}"
    );
}

/// #1792: a held jar's record says it holds its program as a failure, the
/// jar's own, which is how a reader takes it: the record a real held jar
/// writes, not a fixture.
#[test]
fn a_held_jars_record_reads_as_a_failure() {
    let mut h = held_by("error");
    assert_failed(&h, "held");
    std::fs::write(&h.stop, "").expect("stop the program");
    assert!(h.jar.ended(), "the held jar outlived its program");
    let record = spyc_jar::record::path(&h.jar.socket);
    let text = std::fs::read_to_string(&record).unwrap_or_else(|e| format!("({e})"));
    assert!(
        spyc_jar::record::last(&text, spyc_jar::record::Kind::Failure)
            .is_some_and(|t| t.contains("holds its program")),
        "a held jar's record doesn't read as a failure: {text:?}"
    );
}

/// Nothing can attach to a held jar, so once its last connection has gone
/// it ends its program, as a closed terminal would, and goes. The program
/// ignores the hangup, so it takes the kill that follows.
#[test]
fn a_held_jar_ends_its_program_once_nobody_is_connected() {
    let h = held_by("error");
    assert_failed(&h, "held");
    let Held { mut jar, owner, .. } = h;
    let program = jar.program.expect("the program's pid");
    drop(owner);
    assert!(jar.ended(), "the held jar outlived its last connection");
    eventually("the program's end", || !running(program));
}

/// Round 3 of slice J's refuter: a held jar keeps its socket and lock file
/// as a running one does, else a cleaner of `$TMPDIR`, or a logout on Linux,
/// takes both from a held jar left for days, and a spyc that looks then
/// starts its program again beside it. Deleted, both come back, and the jar
/// answers a lookup there; back-dated past any cleaner's age, both are
/// freshened. (A debug build checks every 100 ms here.)
#[test]
fn a_held_jar_keeps_its_socket_and_lock_file() {
    use super::cleaner::{LONG_AGO, back_date, oldest_time};
    let mut h = held_by_env("error", &[("SPYC_JAR_SOCKET_CHECK_MS", Path::new("100"))]);
    assert_held(&mut h, "held");
    let socket = h.jar.socket.clone();
    let lock = spyc_jar::lock::path(&socket);
    std::fs::remove_file(&socket).expect("delete the socket");
    std::fs::remove_file(&lock).expect("delete the lock file");
    eventually("the held jar's socket and lock file back", || {
        socket.exists() && lock.exists()
    });
    let fields = describe_within(&socket).expect("a lookup at the socket made again");
    assert!(!field(&fields, "held").is_empty(), "{fields:?}");
    let long_ago = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(LONG_AGO.unsigned_abs());
    back_date(&socket);
    back_date(&lock);
    eventually("the held jar's files freshened", || {
        oldest_time(&socket) > long_ago && oldest_time(&lock) > long_ago
    });
}

/// Round 4 of slice J's refuter: a held jar whose socket is bound again
/// replaces its acceptor rather than add one. The acceptor on the socket
/// that went kept blocking on a listener nobody can reach, holding it and
/// its spare descriptor, so each rebind cost a thread and two descriptors.
/// Deleted and bound again three times, the held jar has as many
/// descriptors open as before.
#[test]
fn a_held_jar_bound_again_keeps_one_acceptor() {
    use super::timers::open_fds;
    let mut h = held_by_env("error", &[("SPYC_JAR_SOCKET_CHECK_MS", Path::new("100"))]);
    assert_held(&mut h, "held");
    let socket = h.jar.socket.clone();
    let pid = h.jar.process.id();
    let before = open_fds(pid);
    for round in 1..=3 {
        std::fs::remove_file(&socket).expect("delete the socket");
        eventually(&format!("the socket bound again ({round})"), || {
            socket.exists()
        });
        let fields = describe_within(&socket).expect("a lookup at the socket bound again");
        assert!(!field(&fields, "held").is_empty(), "{fields:?}");
    }
    let mut patience = Patience::new("the held jar's descriptors to close");
    // At most as many as before: a lookup's descriptor the jar was still
    // closing as `before` was read may have been counted then.
    while open_fds(pid) > before && !patience.over() {
        std::thread::sleep(Duration::from_millis(50));
    }
    let after = open_fds(pid);
    assert!(
        after <= before,
        "the held jar has {after} descriptors open after three rebinds, {before} before"
    );
}

/// Longer than the 5 s a held jar's write to a connection once took before
/// it gave the connection up (#1922).
const PAST_A_HELD_WRITE: Duration = Duration::from_secs(15);

/// #1922: a held jar counts a connection that crossed gone when it closes,
/// not when a write to it stalls. The requester stops reading, its
/// connection open, and pings on until the jar can't write its answers;
/// held so past the 5 s a held jar's write once took, it reads again, its
/// last ping is answered, and the program lives.
#[test]
fn a_held_jar_keeps_a_connection_that_stops_reading() {
    let h = held_by("error");
    assert_failed(&h, "held");
    let Held { jar, owner, .. } = h;
    let program = jar.program.expect("the program's pid");
    let (mut rx, tx) = owner.split();
    let stop = Arc::new(AtomicBool::new(false));
    let pinger = {
        let (tx, stop) = (tx.clone(), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut n = 0;
            while !stop.load(Ordering::SeqCst) && tx.send(&Msg::Ping { n }).is_ok() {
                n += 1;
            }
        })
    };
    std::thread::sleep(PAST_A_HELD_WRITE);
    stop.store(true, Ordering::SeqCst);
    let last = u64::MAX;
    let mut marked = false;
    let mut patience = Patience::new("the last ping's answer");
    let answered = loop {
        match rx.recv(Duration::from_millis(200)) {
            Ok(Some(Msg::Pong { n })) if n == last => break true,
            Ok(_) => {}
            Err(_) => break false,
        }
        if !marked && pinger.is_finished() {
            marked = true;
            if tx.send(&Msg::Ping { n: last }).is_err() {
                break false;
            }
        }
        patience.tick(String::new);
    };
    let alive = running(program);
    assert!(
        answered && alive,
        "a held jar gave up a connection that only stopped reading: its last ping answered: \
         {answered}, its program alive: {alive}"
    );
}

/// #2090, F20: a held jar's record says how its program ended, and never
/// calls another child's end its program's. A resume that fails at the
/// handover's head doesn't know its holder, so the holder is left for the
/// held jar to reap.
#[test]
fn a_held_jar_records_only_its_programs_end() {
    use crate::fork_lock::Fork as _;
    use spyc_jar::record::Kind;
    let mut h = held_by("head");
    assert_failed(&h, "held");
    let holder = h.holder;
    // It may have gone by itself, its pipe closed.
    let _ = std::process::Command::new(crate::fork_lock::tool("kill"))
        .args(["-KILL", &holder.to_string()])
        .fork_status()
        .expect("kill");
    eventually("the holder to be reaped", || !running(holder));
    std::fs::write(&h.stop, "").expect("stop the program");
    assert!(h.jar.ended(), "the held jar outlived its program");
    let program = h.jar.program.expect("the program's pid");
    let text = std::fs::read_to_string(spyc_jar::record::path(&h.jar.socket))
        .unwrap_or_else(|e| format!("({e})"));
    let ends: Vec<&str> = text
        .lines()
        .filter_map(spyc_jar::record::read)
        .filter(|(kind, _)| *kind == Kind::ProgramEnd)
        .map(|(_, said)| said)
        .collect();
    assert_eq!(
        ends,
        [format!("its program, pid {program}, exited with code 0")],
        "the program {program}, the holder {holder}: {text:?}"
    );
}
