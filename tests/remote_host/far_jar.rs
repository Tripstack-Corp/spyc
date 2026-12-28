//! A tab's jar on a remote host, started once: what the host says of a start
//! whose answer was lost, whichever moment the link was cut at
//! (`remote::far_jar`, #2182).

use std::path::PathBuf;
use std::time::Duration;

use spyc::remote::far_jar::{Began, Word, ask, start};
use spyc::remote::{Link, Ready};

use super::patience::until;
use super::{Far, NAME, connect_bounded};

/// The start of a jar whose program would make `made`, held for an owner that
/// never comes for `hold`.
fn start_of(socket: &str, made: &std::path::Path, hold: Duration) -> Vec<u8> {
    let mut start = spyc_jar::cli::Start {
        token: vec![7; 32],
        socket: PathBuf::from(socket),
        cwd: Some(PathBuf::from("/")),
        rows: 24,
        cols: 80,
        hold: Some(hold),
        exit_linger: None,
        argv: vec![
            "/bin/sh".into(),
            "-c".into(),
            format!(": > '{}'", made.display()),
        ],
    }
    .encode();
    start.extend(spyc_jar::cli::Start::env_bytes(&[]));
    start
}

/// The host readied, and how to reach it.
fn readied(far: &Far) -> (Link, Ready) {
    connect_bounded(far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    far.hosts.connected(NAME).expect("the host readied")
}

/// Ask until the answer is one of `fact`'s.
fn wait_word(link: &Link, at: &Ready, name: &str, socket: &str, fact: impl Fn(&Word) -> bool) {
    let mut last = None;
    until(
        "the host to say what became of the start",
        Duration::from_millis(100),
        || {
            last = Some(ask(link, at, name, socket));
            matches!(&last, Some(Ok(word)) if fact(word))
        },
    );
}

/// A start is found by its name while its jar runs, and gone once it has
/// ended; the same start sent again runs nothing.
#[test]
fn a_start_is_found_by_its_name_and_runs_once() {
    let Some(far) = Far::start() else { return };
    let (link, at) = readied(&far);
    let name = "00000000000000aa";
    let socket = format!("{}/{name}.sock", at.sockets);
    let made = far.host.remote_dir().join("made");
    let input = start_of(&socket, &made, Duration::from_secs(2));
    let Began::Ready(instance) = start(&link, &at, name, &input) else {
        panic!("the start\n{}", far.host.said());
    };
    assert_eq!(
        ask(&link, &at, name, &socket),
        Ok(Word::Runs(Some(instance)))
    );
    assert!(
        matches!(start(&link, &at, name, &input), Began::Refused(_)),
        "the same start again is refused"
    );
    // Its hold runs out, having started nothing.
    wait_word(&link, &at, name, &socket, |w| *w == Word::Gone);
    assert!(
        matches!(start(&link, &at, name, &input), Began::Refused(_)),
        "a start by the name of one that has gone is refused"
    );
    assert!(!made.exists(), "no owner came, so its program never ran");
}

/// The host asked about a start it never had says so, and that start, come
/// late, runs nothing.
#[test]
fn a_start_the_host_never_had_is_called_off() {
    let Some(far) = Far::start() else { return };
    let (link, at) = readied(&far);
    let name = "00000000000000bb";
    let socket = format!("{}/{name}.sock", at.sockets);
    for _ in 0..2 {
        assert_eq!(ask(&link, &at, name, &socket), Ok(Word::Never));
    }
    let made = far.host.remote_dir().join("made");
    let late = start(
        &link,
        &at,
        name,
        &start_of(&socket, &made, Duration::from_secs(60)),
    );
    assert!(matches!(late, Began::Refused(_)), "{late:?}");
    assert_eq!(ask(&link, &at, name, &socket), Ok(Word::Never));
    assert!(!PathBuf::from(&socket).exists(), "no jar at {socket}");
}

/// A far-side `find` that notes each time it runs, with POSIX's primaries alone:
/// how often it has.
fn counting_find(far: &Far) -> impl Fn() -> usize {
    let ran = far.host.local_dir().join("finds");
    super::old_tools::put_find(far, &format!("echo ran >> '{}'", ran.display()));
    move || {
        let text = std::fs::read_to_string(&ran).unwrap_or_default();
        text.lines().count()
    }
}

/// The record of an earlier start, `name`, last written `days` ago, holding
/// `files`.
fn record(starts: &std::path::Path, name: &str, days: u64, files: &[(&str, &str)]) {
    let dir = starts.join(name);
    std::fs::create_dir_all(&dir).expect("a record");
    for (file, said) in files {
        std::fs::write(dir.join(file), format!("{said}\n")).expect("its file");
    }
    let then = std::time::SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
    std::fs::File::open(&dir)
        .and_then(|d| d.set_modified(then))
        .expect("its age");
}

/// A start looks through the last ones' records once, however many there are,
/// and sweeps those of a month ago whose program has gone.
#[test]
fn a_start_looks_once_through_the_records_and_sweeps_the_old() {
    let Some(far) = Far::start() else { return };
    let (link, at) = readied(&far);
    let starts = PathBuf::from(&at.state).join("jar-starts");
    let elsewhere = [("boot", "00000000-another-boot pid:[1]")];
    for n in 0..30 {
        record(
            &starts,
            &format!("00000000000001{n:02}"),
            2,
            &[("said", "failed so")],
        );
    }
    record(&starts, "0000000000000200", 40, &[("off", "")]);
    record(&starts, "0000000000000201", 40, &[("said", "failed so")]);
    record(&starts, "0000000000000202", 40, &elsewhere);
    let finds = counting_find(&far);
    let name = "00000000000000ee";
    let socket = format!("{}/{name}.sock", at.sockets);
    let made = far.host.remote_dir().join("made");
    let input = start_of(&socket, &made, Duration::from_secs(1));
    let began = start(&link, &at, name, &input);
    assert!(matches!(began, Began::Ready(_)), "{began:?}");
    until("the old records to go", Duration::from_millis(20), || {
        !starts.join("0000000000000200").exists() && !starts.join("0000000000000201").exists()
    });
    assert!(
        starts.join("0000000000000202").exists(),
        "another machine's is kept"
    );
    assert_eq!(super::names_in(&starts).len(), 32, "a recent one went");
    assert_eq!(finds(), 1, "a look for each record");
}

/// No start waits for that look.
#[test]
fn no_start_waits_for_the_records_to_be_swept() {
    let Some(far) = Far::start() else { return };
    let (link, at) = readied(&far);
    let starts = PathBuf::from(&at.state).join("jar-starts");
    record(&starts, "0000000000000200", 40, &[("off", "")]);
    let held = far.host.hold_far("find", "");
    let name = "00000000000000ff";
    let socket = format!("{}/{name}.sock", at.sockets);
    let made = far.host.remote_dir().join("made");
    let input = start_of(&socket, &made, Duration::from_secs(1));
    let sent = std::thread::spawn(move || start(&link, &at, name, &input));
    until(
        "the start to be answered",
        Duration::from_millis(20),
        || sent.is_finished(),
    );
    let began = sent.join().expect("the start's thread");
    assert!(matches!(began, Began::Ready(_)), "{began:?}");
    held.go();
}

/// The link cut with a start on its way, held there before it ran anything:
/// the start may have been one, the host asked over a new connection says it
/// never was, and once let go it runs nothing.
#[test]
fn a_start_cut_on_its_way_is_called_off_and_never_runs_late() {
    let Some(mut far) = Far::start() else { return };
    let (link, at) = readied(&far);
    let name = "00000000000000cc";
    let socket = format!("{}/{name}.sock", at.sockets);
    let made = far.host.remote_dir().join("made");
    // The start sees to the records' directory before it makes its own, and
    // goes on once let go.
    let held = far.host.hold_far("chmod", "trap 'exit 0' EXIT");
    let sent = {
        let input = start_of(&socket, &made, Duration::from_secs(60));
        std::thread::spawn(move || start(&link, &at, name, &input))
    };
    held.wait_began(|| far.host.said());
    far.host.kill_link();
    let began = sent.join().expect("the start's thread");
    assert!(matches!(began, Began::Unheard(_)), "{began:?}");
    held.remove();
    let (link, at) = readied(&far);
    assert_eq!(ask(&link, &at, name, &socket), Ok(Word::Never));
    held.go();
    far.host.reconnect();
    // It has gone on once the shell that ran it has ended.
    until("the held start to end", Duration::from_millis(100), || {
        let ps = far.host.run("ps -e -o args= | grep -c jar-start[s]");
        String::from_utf8_lossy(&ps.stdout).trim() == "0"
    });
    assert_eq!(ask(&link, &at, name, &socket), Ok(Word::Never));
    assert!(!PathBuf::from(&socket).exists(), "no jar at {socket}");
}
