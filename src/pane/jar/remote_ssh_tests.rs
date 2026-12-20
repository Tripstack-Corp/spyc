//! A remote tab's jar on a real OpenSSH host (`tests/common/ssh_host.rs`):
//! started through the master with `--detach`, reached through the forward the
//! master adds, its lock asked there, and taken back by its token and
//! instance. Each skips, saying why, where OpenSSH can't run; on CI's Linux
//! jobs it fails instead.

#[path = "../../../tests/common/ssh_host.rs"]
pub mod ssh_host;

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
    let link = Link::helper(
        client.program,
        client.args,
        client.env,
        Some(host.control_socket()),
        client.host.to_string(),
    );
    let binary = built_jar();
    let remote = RemotePlace {
        host: "buildbox".into(),
        far: Arc::new(link),
        jar_sha256: super::super::store::file_sha256(&binary).unwrap(),
        binary: binary.display().to_string(),
        sockets: sockets.display().to_string(),
        forwards: forwards_dir(&place.dirs),
        mcp: None,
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
            cwd: None,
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
    assert_eq!(
        at.far
            .probe(&at.binary, &at.jar_sha256, &jar.socket)
            .unwrap(),
        Probe::Held
    );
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

/// A far `spyc-jar` that isn't the one spyc checked is never started: the
/// start checks the file from inside its directory and runs it from there
/// (#2289).
#[test]
fn a_far_spyc_jar_that_isnt_this_builds_is_never_started() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let dir = TestDir::new("rsx");
    let (place, at) = places(dir.path(), &host);
    let entry = dir.path().join("entry");
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&entry)
        .unwrap();
    let ran = dir.path().join("planted-ran");
    crate::fork_lock::write_program(
        entry.join("spyc-jar"),
        format!(
            "#!/bin/sh\n: > '{}'\nexec '{}' \"$@\"\n",
            ran.display(),
            built_jar().display()
        ),
    )
    .unwrap();
    let at = RemotePlace {
        binary: entry.join("spyc-jar").display().to_string(),
        ..at
    };
    let got = started(&spec(place, at, None), dir.path());
    assert!(!ran.exists(), "the planted spyc-jar ran");
    assert!(got.is_err(), "a start went through with another spyc-jar");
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
    assert_eq!(
        at.far.probe(&at.binary, &at.jar_sha256, &never).unwrap(),
        Probe::None
    );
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

/// A remote tab's program reaches this spyc's MCP through the real forward
/// back the master adds: its `SPYC_MCP_SOCK` names the far end, in a
/// directory there that is the user's alone, its jar's `owner_mcp` names it
/// too, and an agent there calls `get_spyc_context` and `report_status`
/// through it.
#[test]
fn a_remote_program_reaches_this_spyc_through_the_reverse_forward() {
    use std::os::unix::fs::PermissionsExt;
    let Some(host) = SshHost::start() else {
        return;
    };
    let dir = TestDir::new("rsm");
    let (place, mut at) = places(dir.path(), &host);
    let local = dir.path().join("mcp.sock");
    let ctx = dir.path().join("context.json");
    std::fs::write(&ctx, "{}").unwrap();
    let seen = super::tests::an_mcp_server_at(&local, &ctx);
    at.mcp = Some(super::super::mcp_back::McpBack::new(local));
    let said = dir.path().join("said");
    let jarred = spawn(
        &spec(place, at.clone(), None),
        "sh",
        &[
            "sh".into(),
            "-c".into(),
            format!(
                "printf '%s.' \"$SPYC_MCP_SOCK\" > {}; exec cat",
                said.display()
            ),
        ],
        dir.path(),
        (24, 80),
        &[("SPYC_MCP_SOCK".into(), "/nowhere/here.sock".into())],
        (
            crate::pane::earlier::Earlier::None,
            &crate::pane::earlier::Forget::default(),
        ),
    )
    .unwrap_or_else(|e| panic!("the remote start: {e:#}\n{}", host.said()));
    let jar = jarred.remote.expect("the start's record");
    let back = super::tests::written(&said);
    let there = super::super::mcp_back::far_dir(&at.sockets);
    assert_eq!(back, format!("{there}/mcp.sock"), "SPYC_MCP_SOCK");
    let mode = std::fs::metadata(&there).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700, "the far directory is open to others");
    let mut patience = crate::patience::Patience::new("the far jar to name its owner's MCP");
    while field(Path::new(&jar.socket), "owner_mcp").is_none() {
        patience.tick(|| host.said());
        std::thread::sleep(LOOK_AGAIN);
    }
    assert_eq!(
        field(Path::new(&jar.socket), "owner_mcp").as_deref(),
        Some(back.as_str())
    );
    let stream = std::os::unix::net::UnixStream::connect(&back)
        .unwrap_or_else(|e| panic!("connect {back}: {e}\n{}", host.said()));
    let mut agent = crate::mcp::test_support::Conn::over(stream);
    agent.initialize(Some("remote-tab"));
    let context = agent.tool("get_spyc_context", serde_json::json!({}));
    assert_eq!(context["pane"]["id"], "remote-tab", "{context}");
    agent.tool("report_status", serde_json::json!({"status": "blocked"}));
    assert!(
        seen.try_iter().any(|c| matches!(c,
            crate::mcp_cmd::McpCommand::ReportStatus { pane_id, status, .. }
                if pane_id.as_deref() == Some("remote-tab") && status == "blocked")),
        "the far agent's report_status never reached the loop"
    );
}

/// The far `spyc` runs through the master to wire the far user's agents,
/// and nothing else is asked of it.
#[test]
fn the_far_spyc_wires_its_agents_through_the_master() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let dir = TestDir::new("rsw");
    let (_, at) = places(dir.path(), &host);
    let spyc = dir.path().join("far-spyc");
    let wired = dir.path().join("wired");
    crate::fork_lock::write_program(
        &spyc,
        format!("#!/bin/sh\nprintf '%s\\n' \"$*\" > {}\n", wired.display()),
    )
    .unwrap();
    at.far
        .wire(&spyc.display().to_string())
        .unwrap_or_else(|e| panic!("the wiring: {e:#}\n{}", host.said()));
    assert_eq!(
        std::fs::read_to_string(&wired).unwrap(),
        "--install-agents=all\n"
    );
}

/// A remote tab's start, through `at`'s link, of a program that prints the
/// `SSH_AUTH_SOCK` it was given to `said` and goes on running; `env` is the
/// tab's own environment here.
fn printing_its_agent(
    place: Place,
    at: RemotePlace,
    dir: &Path,
    env: &[(String, String)],
    said: &Path,
) -> Jarred {
    spawn(
        &spec(place, at, None),
        "sh",
        &[
            "sh".into(),
            "-c".into(),
            format!(
                "printf '%s.' \"${{SSH_AUTH_SOCK-unset}}\" > {}; exec cat",
                said.display()
            ),
        ],
        dir,
        (24, 80),
        env,
        (
            crate::pane::earlier::Earlier::None,
            &crate::pane::earlier::Forget::default(),
        ),
    )
    .unwrap_or_else(|e| panic!("the remote start: {e:#}"))
}

/// Whether an agent holding a key answers at `socket`.
fn an_agent_answers(socket: &str) -> bool {
    use crate::fork_lock::Fork as _;
    std::process::Command::new("ssh-add")
        .arg("-l")
        .env("SSH_AUTH_SOCK", socket)
        .stdin(std::process::Stdio::null())
        .fork_output()
        .is_ok_and(|out| out.status.success())
}

/// A user whose own ssh configuration says `ForwardAgent` for the host,
/// with an agent running here: spyc's master and the start through it
/// forward no agent, so the far program has no `SSH_AUTH_SOCK` and no
/// agent to reach.
#[test]
fn a_remote_program_gets_no_agent_when_the_users_ssh_config_forwards_one() {
    let Some(mut host) = SshHost::start() else {
        return;
    };
    let client = host.agent_forwarding_client();
    let dir = TestDir::new("rsf");
    let (place, at) = places(dir.path(), &host);
    let ssh = crate::remote::Ssh {
        program: client.program,
        args: client.args,
        env: client.env,
        control_dir: dir.path().join("ctl"),
        alive: crate::remote::Alive::default(),
    };
    // spyc's own master, as `:remote connect` makes it, ended before the
    // host checks that nothing it started still runs.
    let hosts = crate::remote::Hosts::default();
    let master = hosts
        .master(&ssh, "buildbox", client.host)
        .unwrap_or_else(|e| panic!("spyc's master: {e}\n{}", host.said()));
    let at = RemotePlace {
        far: Arc::new(master.link(&ssh)),
        ..at
    };
    let said = dir.path().join("said");
    let _jarred = printing_its_agent(place, at, dir.path(), &[], &said);
    let seen = super::tests::written(&said);
    assert_eq!(
        seen,
        "unset",
        "the far program was given an agent (one answers there: {})\n{}",
        an_agent_answers(&seen),
        host.said()
    );
}

/// The `SSH_AUTH_SOCK` a tab gets here (`pane::ssh_agent`'s link) names a
/// socket of this machine's: a remote tab's program never sees it.
#[test]
fn a_remote_program_never_sees_this_machines_agent_link() {
    let Some(host) = SshHost::start() else {
        return;
    };
    let dir = TestDir::new("rsl");
    let (place, at) = places(dir.path(), &host);
    let link = dir.path().join("ssh-agents").join("remote-tab");
    let said = dir.path().join("said");
    // What `Pane::launch` gives every tab while spyc has an agent.
    let env = [("SSH_AUTH_SOCK".to_string(), link.display().to_string())];
    let _jarred = printing_its_agent(place, at, dir.path(), &env, &said);
    let seen = super::tests::written(&said);
    assert_ne!(
        seen,
        link.display().to_string(),
        "this machine's agent link reached the far program\n{}",
        host.said()
    );
    assert_eq!(seen, "unset", "SSH_AUTH_SOCK\n{}", host.said());
}
