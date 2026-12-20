//! A remote tab's jar on a real OpenSSH host (`tests/common/ssh_host.rs`):
//! started through the master with `--detach`, reached through the forward the
//! master adds, its lock asked there, and taken back by its token and
//! instance. Each skips, saying why, where OpenSSH can't run; on CI's Linux
//! jobs it fails instead.

#[path = "../../../tests/common/ssh_host.rs"]
pub(super) mod ssh_host;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::super::place::{HOLD, Place, RemotePlace, forwards_dir};
use super::super::test_dir::{TestDir, built_jar};
use super::super::{Jarred, Spec, spawn, tokens};
use super::{Link, Probe, Remote};
use ssh_host::SshHost;

/// How often the test looks again at the far jar's owner.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// This spyc's place in `dir`, and `host`'s, whose jars' sockets are in
/// `dir/far`: the far side is this machine, so the test's end finds them.
pub(super) fn places(dir: &Path, host: &SshHost) -> (Place, RemotePlace) {
    let place = Place {
        binary: "/nonexistent".into(),
        dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
        tokens: dir.join("tokens"),
        hold: HOLD,
        repaint_hold: super::super::repaint::REPAINT_HOLD,
    };
    place.prepare().unwrap();
    let sockets = dir.join("far");
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&sockets)
        .unwrap();
    let client = host.client();
    let link = Link {
        program: client.program,
        args: client.args,
        env: client.env,
        control: None,
        alias: client.host.to_string(),
    };
    let remote = RemotePlace {
        host: "buildbox".into(),
        far: Arc::new(link),
        binary: built_jar().display().to_string(),
        sockets: sockets.display().to_string(),
        forwards: forwards_dir(&place.dirs),
    };
    (place, remote)
}

pub(super) fn spec(
    place: Place,
    at: RemotePlace,
    saved: Option<crate::state::sessions::SavedRemote>,
) -> Spec {
    Spec {
        place,
        name: "0123456789abcdef".into(),
        adopt: None,
        adopt_process: None,
        retake: false,
        replay_from: None,
        exit_linger: None,
        watch: None,
        remote: Some(Box::new(Remote {
            place: Some(at),
            saved,
        })),
    }
}

fn started(spec: &Spec, dir: &Path) -> anyhow::Result<Jarred> {
    spawn(
        spec,
        "sh",
        &["sh".into(), "-c".into(), "exec cat".into()],
        dir,
        (24, 80),
        &[("SPYC_REMOTE_TEST".into(), "1".into())],
        (
            crate::pane::earlier::Earlier::None,
            &crate::pane::earlier::Forget::default(),
        ),
    )
}

pub(super) fn field(socket: &Path, key: &str) -> Option<String> {
    spyc_jar::client::describe(socket)
        .ok()?
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// A remote tab's jar starts on the host through its master, `ready` naming
/// its instance; this spyc owns it through the forward; the host says its
/// lock is held; and once this spyc lets it go, it is taken back through
/// the forward by its token and instance, the program it started still
/// running.
#[test]
fn a_remote_jar_starts_through_the_master_and_is_taken_back_through_the_forward() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let dir = TestDir::new("rsh");
    let (place, at) = places(dir.path(), &host);
    let jarred = started(&spec(place.clone(), at.clone(), None), dir.path())
        .unwrap_or_else(|e| panic!("the remote start: {e:#}\n{}", host.said()));
    let jar = jarred.remote.clone().expect("the start's record");
    let far = Path::new(&jar.socket);
    assert_eq!(field(far, "instance"), Some(jar.instance.clone()));
    assert!(field(far, "owner").is_some_and(|o| o.starts_with("connected")));
    let program = field(far, "program_pid").expect("the program runs");
    assert_eq!(at.far.probe(&at.binary, &jar.socket).unwrap(), Probe::Held);
    // Let go as a detach does: a dropped `Jarred` keeps its connection
    // while its reader runs.
    jarred
        .signals
        .as_ref()
        .expect("the start owns its jar")
        .close();
    drop(jarred);
    let mut patience = crate::patience::Patience::new("the jar to hear its owner go");
    while field(far, "owner").is_some_and(|o| o.starts_with("connected")) {
        patience.tick(|| host.said());
        std::thread::sleep(LOOK_AGAIN);
    }
    let back = started(&spec(place, at, Some(jar.saved())), dir.path())
        .unwrap_or_else(|e| panic!("the take-back: {e:#}\n{}", host.said()));
    assert!(back.adoption.is_some(), "the jar wasn't taken back");
    assert_eq!(back.remote.as_ref(), Some(&jar));
    assert_eq!(
        field(far, "program_pid"),
        Some(program),
        "the program started again"
    );
}

/// The host's word on a socket no jar ever made: no lock to read.
#[test]
fn the_host_says_none_of_a_socket_no_jar_made() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let dir = TestDir::new("rsn");
    let (_, at) = places(dir.path(), &host);
    let never = format!("{}/ffffffffffffffff.sock", at.sockets);
    assert_eq!(at.far.probe(&at.binary, &never).unwrap(), Probe::None);
}

/// With the master gone, a start fails, logs in no other way, and leaves
/// no jar there and no token here.
#[test]
fn a_start_with_the_master_gone_starts_nothing_and_keeps_no_token() {
    let Some(mut host) = SshHost::start() else {
        return;
    };
    let dir = TestDir::new("rsk");
    let (place, at) = places(dir.path(), &host);
    host.kill_link();
    let failed = started(&spec(place.clone(), at.clone(), None), dir.path());
    assert!(failed.is_err(), "a start went through without its master");
    let socket = at.socket("0123456789abcdef");
    assert!(
        Path::new(&socket).symlink_metadata().is_err(),
        "a jar started there"
    );
    assert!(
        tokens::load(&place, &at.forward_of(&socket)).is_none(),
        "the token stayed"
    );
}
