//! A remote tab's jar (#2182), its host stood in for here: a far side whose
//! jars are this build's `spyc-jar`, started as `--detach` starts them, and a
//! forward that relays a socket here to one there as ssh's does, accepting
//! and closing a connection when nothing listens there. The OpenSSH runs are
//! `remote_ssh_tests`'.

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::super::place::{HOLD, Place, RemotePlace};
use super::super::test_dir::{TestDir, built_jar};
use super::super::{Jarred, Spec, spawn, tokens};
use super::{Far, Probe, Ready, Remote, RemoteJar, parse_probe, parse_ready};
use crate::state::sessions::SavedRemote;

const HOST: &str = "buildbox";

/// How long a take-back holds the program's repaint, as the other jar tests
/// do: long enough for one under load.
const REPAINT_HOLD: Duration = Duration::from_secs(2);

/// A far side on this machine: starts this build's jar, relays forwards,
/// and answers probes from a list.
#[derive(Debug, Default)]
pub(super) struct FarHere {
    pub(super) starts: AtomicUsize,
    pub(super) probes: Mutex<Vec<Probe>>,
    pub(super) probed: AtomicUsize,
    forwarded: Mutex<Vec<PathBuf>>,
}

impl Far for FarHere {
    fn start(&self, binary: &str, input: &[u8]) -> anyhow::Result<Ready> {
        use crate::fork_lock::Fork;
        self.starts.fetch_add(1, SeqCst);
        let stdin = crate::child_io::input(input)?;
        let (mut out, theirs) = crate::child_io::output()?;
        crate::test_jars::tie(&mut std::process::Command::new(binary))
            .args(["--wire", "1", "--detach", "--env"])
            .stdin(stdin)
            .stdout(theirs)
            .stderr(std::process::Stdio::null())
            .fork_status()?;
        let said = crate::child_io::written(&mut out, 4096)?;
        parse_ready(
            String::from_utf8_lossy(&said)
                .lines()
                .next()
                .unwrap_or_default(),
        )
    }

    fn forward(&self, local: &Path, socket: &str) -> anyhow::Result<()> {
        {
            let mut forwarded = self
                .forwarded
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if forwarded.iter().any(|f| f == local) {
                return Ok(());
            }
            forwarded.push(local.to_path_buf());
        }
        relay(local, PathBuf::from(socket));
        Ok(())
    }

    fn probe(&self, _binary: &str, _socket: &str) -> anyhow::Result<Probe> {
        self.probed.fetch_add(1, SeqCst);
        let mut probes = self.probes.lock().unwrap_or_else(PoisonError::into_inner);
        anyhow::ensure!(
            !probes.is_empty(),
            "the probe ran past the answers the test gave"
        );
        Ok(probes.remove(0))
    }
}

/// A forward from `local` to `far`, as ssh relays one: each connection
/// here is joined to one there, or accepted and closed when nothing there
/// takes it.
fn relay(local: &Path, far: PathBuf) {
    let listener = UnixListener::bind(local).unwrap();
    std::thread::spawn(move || {
        for near in listener.incoming() {
            let Ok(near) = near else { continue };
            let Ok(there) = UnixStream::connect(&far) else {
                drop(near);
                continue;
            };
            pipe(near.try_clone().unwrap(), there.try_clone().unwrap());
            pipe(there, near);
        }
    });
}

fn pipe(mut from: UnixStream, mut to: UnixStream) {
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut from, &mut to);
        let _ = to.shutdown(std::net::Shutdown::Both);
    });
}

/// This spyc's place in `dir`, and the host's, whose sockets are in
/// `dir/far`.
pub(super) fn places(dir: &Path, far: Arc<FarHere>) -> (Place, RemotePlace) {
    let place = Place {
        binary: "/nonexistent".into(),
        dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
        tokens: dir.join("tokens"),
        hold: HOLD,
        repaint_hold: REPAINT_HOLD,
    };
    place.prepare().unwrap();
    let sockets = dir.join("far");
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&sockets)
        .unwrap();
    let remote = RemotePlace {
        host: HOST.into(),
        far,
        binary: built_jar().display().to_string(),
        sockets: sockets.display().to_string(),
        forwards: super::super::place::forwards_dir(&place.dirs),
    };
    (place, remote)
}

/// A spec for the tab named `tab`, its jar on `at` when given, restoring
/// `saved` when given.
pub(super) fn spec(place: Place, at: Option<RemotePlace>, saved: Option<SavedRemote>) -> Spec {
    Spec {
        place,
        name: "0123456789abcdef".into(),
        adopt: None,
        adopt_process: None,
        retake: false,
        replay_from: None,
        exit_linger: None,
        watch: None,
        remote: Some(Box::new(Remote { place: at, saved })),
    }
}

/// Start `spec`'s tab running `script` in `sh`.
pub(super) fn started(spec: &Spec, script: &str, dir: &Path) -> anyhow::Result<Jarred> {
    spawn(
        spec,
        "sh",
        &["sh".into(), "-c".into(), script.into()],
        dir,
        (24, 80),
        &[],
        (
            crate::pane::earlier::Earlier::None,
            &crate::pane::earlier::Forget::default(),
        ),
    )
}

/// A jar another spyc started on the far side for the tab named in
/// [`spec`], running `script` at once, its token kept here by its
/// forward's name: what a restore finds. Its record.
pub(super) fn a_far_jar(place: &Place, at: &RemotePlace, script: &str) -> RemoteJar {
    let socket = at.socket("0123456789abcdef");
    let token = tokens::new().unwrap();
    tokens::save(place, &at.forward_of(&socket), &token).unwrap();
    let input = spyc_jar::cli::Start {
        token,
        socket: PathBuf::from(&socket),
        cwd: None,
        rows: 24,
        cols: 80,
        hold: None,
        exit_linger: None,
        argv: ["sh", "-c", script].map(String::from).to_vec(),
    }
    .encode()
    .into_iter()
    .chain(spyc_jar::cli::Start::env_bytes(&[]))
    .collect::<Vec<u8>>();
    let ready = at.far.start(&at.binary, &input).unwrap();
    RemoteJar {
        host: HOST.into(),
        socket,
        instance: ready.instance,
    }
}

/// No program of the tab's started here: no local jar at its socket.
pub(super) fn nothing_started_here(place: &Place) {
    let own = place.socket("0123456789abcdef");
    assert!(
        own.symlink_metadata().is_err(),
        "a local jar was started at {}",
        own.display()
    );
}

/// A remote tab's jar is taken back by its token and its instance through
/// the forward, its program untouched, and no process of another host is
/// named: the tab keeps the jar's record, and names no pid.
#[test]
fn a_remote_jar_is_taken_back_by_its_token_and_instance_and_names_no_process() {
    let dir = TestDir::new("rt");
    let far = Arc::new(FarHere::default());
    let (place, at) = places(dir.path(), Arc::clone(&far));
    let jar = a_far_jar(&place, &at, "echo FAR-RUNS; exec cat");
    let spec = spec(place.clone(), Some(at), Some(jar.saved()));
    let jarred = started(&spec, "echo STARTED-HERE", dir.path()).unwrap();
    assert!(jarred.adoption.is_some(), "the tab wasn't taken back");
    assert!(jarred.signals.is_some(), "the tab was left detached");
    assert_eq!(jarred.remote.as_ref(), Some(&jar), "the tab's record");
    assert_eq!(jarred.process, None, "a remote jar named as a process here");
    assert_eq!(
        jarred.program, None,
        "a remote program named as a process here"
    );
    assert_eq!(
        far.starts.load(SeqCst),
        1,
        "a jar was started beside the one taken back"
    );
    nothing_started_here(&place);
}

/// A jar at the saved socket that says another instance is another jar:
/// nothing is taken from it or started, the tab is left detached keeping its
/// record, and its token stays.
#[test]
fn a_jar_of_another_instance_is_left_and_nothing_starts() {
    let dir = TestDir::new("ri");
    let far = Arc::new(FarHere::default());
    let (place, at) = places(dir.path(), Arc::clone(&far));
    let mut jar = a_far_jar(&place, &at, "exec cat");
    let real = std::mem::replace(&mut jar.instance, "00000000000000ff".into());
    assert_ne!(
        real, jar.instance,
        "premise: the saved instance isn't the jar's"
    );
    let spec = spec(place.clone(), Some(at.clone()), Some(jar.saved()));
    let jarred = started(&spec, "true", dir.path()).unwrap();
    assert!(jarred.signals.is_none(), "another instance's jar was taken");
    assert_eq!(jarred.remote.as_ref(), Some(&jar), "the record was lost");
    assert_eq!(far.starts.load(SeqCst), 1, "a jar was started");
    assert!(
        tokens::load(&place, &at.forward_of(&jar.socket)).is_some(),
        "the token went"
    );
    nothing_started_here(&place);
}

/// A forward that accepts and closes (nothing at the far socket) is no
/// fact: the host's lock decides. `held` is asked again, and only `free`
/// lets the tab start afresh on the host.
#[test]
fn a_jar_that_doesnt_answer_is_judged_by_the_hosts_lock() {
    let dir = TestDir::new("rp");
    let far = Arc::new(FarHere::default());
    *far.probes.lock().unwrap() = vec![Probe::Held, Probe::Held, Probe::Free];
    let (place, at) = places(dir.path(), Arc::clone(&far));
    let gone = RemoteJar {
        host: HOST.into(),
        socket: at.socket("0123456789abcdef"),
        instance: "00000000000000aa".into(),
    };
    tokens::save(
        &place,
        &at.forward_of(&gone.socket),
        b"0123456789abcdef0123",
    )
    .unwrap();
    let spec = spec(place.clone(), Some(at), Some(gone.saved()));
    let jarred = started(&spec, "exec cat", dir.path()).unwrap();
    assert_eq!(
        far.probed.load(SeqCst),
        3,
        "held wasn't asked again, or free was"
    );
    assert_eq!(
        far.starts.load(SeqCst),
        1,
        "the gone jar's tab didn't start afresh there"
    );
    let fresh = jarred.remote.expect("the fresh jar's record");
    assert_ne!(fresh.instance, gone.instance);
    assert!(jarred.signals.is_some());
    nothing_started_here(&place);
}

/// With no lock to read, or no answer from the host, nothing is told: the
/// tab is left detached, nothing starts and the token stays.
#[test]
fn a_jar_the_host_cant_tell_of_leaves_the_tab_detached() {
    let dir = TestDir::new("rn");
    let far = Arc::new(FarHere::default());
    *far.probes.lock().unwrap() = vec![Probe::None];
    let (place, at) = places(dir.path(), Arc::clone(&far));
    let jar = RemoteJar {
        host: HOST.into(),
        socket: at.socket("0123456789abcdef"),
        instance: "00000000000000bb".into(),
    };
    tokens::save(&place, &at.forward_of(&jar.socket), b"0123456789abcdef0123").unwrap();
    let spec = spec(place.clone(), Some(at.clone()), Some(jar.saved()));
    let jarred = started(&spec, "true", dir.path()).unwrap();
    assert!(jarred.signals.is_none());
    assert_eq!(jarred.remote.as_ref(), Some(&jar));
    assert_eq!(far.starts.load(SeqCst), 0, "a jar was started");
    assert!(tokens::load(&place, &at.forward_of(&jar.socket)).is_some());
    nothing_started_here(&place);
}

/// A remote tab's record restored with no connection to its host starts
/// nothing here or there, and keeps the record; so does one that isn't whole.
#[test]
fn a_remote_record_with_no_host_or_not_whole_starts_nothing() {
    let dir = TestDir::new("rh");
    let (place, _) = places(dir.path(), Arc::new(FarHere::default()));
    let whole = SavedRemote {
        host: HOST.into(),
        instance: "00000000000000cc".into(),
        socket: "/far/0123456789abcdef.sock".into(),
    };
    for saved in [whole, SavedRemote::default()] {
        let spec = spec(place.clone(), None, Some(saved.clone()));
        let jarred = started(&spec, "true", dir.path()).unwrap();
        assert!(jarred.signals.is_none(), "{saved:?} started");
        assert!(jarred.socket.is_none(), "{saved:?} names a local jar");
        assert_eq!(jarred.remote.map(|r| r.saved()), Some(saved));
        nothing_started_here(&place);
    }
}

/// A restore of a saved remote tab asks for its jar on its host, never a
/// local socket: the spec carries the record and no local jar to adopt.
#[test]
fn a_restored_remote_tab_adopts_no_local_socket() {
    let dir = TestDir::new("rr");
    let (place, _) = places(dir.path(), Arc::new(FarHere::default()));
    let tab: crate::state::sessions::SavedTab = serde_json::from_value(serde_json::json!({
        "command": "claude", "label": "claude", "cwd": "/w",
        "remote": {"host": HOST, "instance": "00000000000000dd", "socket": "/far/a.sock"}
    }))
    .unwrap();
    let spec = super::super::spec_for(Some(place), "0123456789abcdef", Some(&tab)).unwrap();
    assert_eq!(spec.adopt, None, "a remote tab adopts a local socket");
    assert_eq!(spec.adopt_process, None);
    let remote = spec.remote.expect("the remote side");
    assert_eq!(remote.saved, tab.remote);
    assert!(remote.place.is_none());
}

/// A fresh remote tab starts its jar on the host, takes it through the
/// forward, and records host, socket and the `ready` line's instance, no pid.
#[test]
fn a_remote_start_records_its_jar_and_no_process() {
    let dir = TestDir::new("rs");
    let far = Arc::new(FarHere::default());
    let (place, at) = places(dir.path(), Arc::clone(&far));
    let spec = spec(place.clone(), Some(at.clone()), None);
    let jarred = started(&spec, "exec cat", dir.path()).unwrap();
    let jar = jarred.remote.clone().expect("the record");
    assert_eq!(jar.host, HOST);
    assert_eq!(jar.socket, at.socket("0123456789abcdef"));
    let said = spyc_jar::client::describe(Path::new(&jar.socket)).unwrap();
    let field = |k: &str| {
        said.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(field("instance"), Some(jar.instance.clone()));
    assert!(field("owner").is_some_and(|o| o.starts_with("connected")));
    assert_eq!(jarred.process, None);
    assert_eq!(jarred.program, None);
    assert_eq!(
        jarred.socket.as_deref(),
        Some(at.forward_of(&jar.socket).as_path())
    );
    nothing_started_here(&place);
}

/// A remote tab's host keeps its jar's record for a save, and names no
/// process of its own for it: the save writes the record in place of a
/// local socket and pid.
#[test]
fn a_remote_tabs_host_keeps_its_jars_record_and_no_process() {
    let dir = TestDir::new("rk");
    let far = Arc::new(FarHere::default());
    let (place, at) = places(dir.path(), Arc::clone(&far));
    let spec = spec(place, Some(at), None);
    let jarred = started(&spec, "exec cat", dir.path()).unwrap();
    let jar = jarred.remote.clone();
    let host = crate::pane::pty_host::PtyHost::around_jar(jarred, (24, 80)).unwrap();
    assert!(jar.is_some(), "the start made no record");
    assert_eq!(host.remote_jar(), jar.as_ref(), "the host lost the record");
    assert_eq!(host.jar_facts().process, None);
    assert_eq!(host.jar_facts().program(), None);
    assert_eq!(
        host.process_id(),
        None,
        "a far pid read as one of this host's"
    );
}

/// A forward's name is 16 hex digits, as a pane jar's socket is, so the
/// sweep of session tokens never takes its token; and it differs by host.
#[test]
fn a_forwards_name_is_a_pane_jars_and_differs_by_host() {
    let dir = TestDir::new("rf");
    let (_, at) = places(dir.path(), Arc::new(FarHere::default()));
    let forward = at.forward_of("/far/a.sock");
    let stem = forward.file_stem().unwrap().to_str().unwrap();
    assert!(
        stem.len() == 16 && stem.bytes().all(|b| b.is_ascii_hexdigit()),
        "{stem}"
    );
    let other = RemotePlace {
        host: "otherbox".into(),
        ..at
    };
    assert_ne!(forward, other.forward_of("/far/a.sock"));
}

#[test]
fn ready_and_probe_lines_read_as_the_jar_prints_them() {
    assert_eq!(
        parse_ready("ready 4242 5d41402abc4b2a76\n").unwrap(),
        Ready {
            pid: 4242,
            instance: "5d41402abc4b2a76".into()
        }
    );
    let failed = parse_ready("failed a jar is already listening on /s").unwrap_err();
    assert!(format!("{failed:#}").contains("already listening"));
    assert!(parse_ready("").is_err());
    assert!(parse_ready("ready 1").is_err());
    assert_eq!(parse_probe("held\n").unwrap(), Probe::Held);
    assert_eq!(parse_probe("free").unwrap(), Probe::Free);
    assert_eq!(parse_probe("none").unwrap(), Probe::None);
    assert!(parse_probe("busy").is_err());
}
