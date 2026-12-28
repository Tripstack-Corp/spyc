//! The user's own port forwards stay the user's: a host whose entry in
//! the user's ssh configuration forwards ports is connected whether or not
//! those ports are taken, and spyc's master takes none of them.

use std::io::BufRead;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;

use spyc::remote::{ForwardRequest, ForwardSpec, Link};

use super::fork_lock::Fork;
use super::{Far, NAME, connect_bounded, holds_this_build, with_config};

/// A port on `127.0.0.1` held by the test, as the user's own session to
/// the host holds its forwards.
fn taken() -> (TcpListener, u16) {
    let held = TcpListener::bind("127.0.0.1:0").expect("a port to hold");
    let port = held.local_addr().expect("its address").port();
    (held, port)
}

/// A port on `127.0.0.1` that was free a moment ago.
fn free() -> u16 {
    taken().1
}

/// A host whose entry in the user's ssh configuration forwards ports
/// already taken, a `LocalForward`, a `DynamicForward` and a
/// `RemoteForward`, as while the user's own session to it holds them:
/// spyc's connection asks for none of them, so it connects and readies the
/// host.
#[test]
fn a_host_whose_ssh_config_forwards_ports_already_taken_is_readied() {
    let (_local, local) = taken();
    let (_dynamic, dynamic) = taken();
    let (_remote, remote) = taken();
    let Some(mut far) = Far::start() else { return };
    let sshd = far.host.port();
    with_config(
        &mut far,
        &format!(
            "  LocalForward 127.0.0.1:{local} 127.0.0.1:{sshd}\n  \
             DynamicForward 127.0.0.1:{dynamic}\n  \
             RemoteForward 127.0.0.1:{remote} 127.0.0.1:{sshd}\n"
        ),
    );
    let ready =
        connect_bounded(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    assert!(
        holds_this_build(Path::new(&ready.entry)),
        "this build in {}",
        ready.entry
    );
}

/// Whether the master behind `link` holds the forward `spec`, an `-L` or a `-D`
/// as `flag` says: it is asked to cancel it, and says when it has none such,
/// though `ssh` ends well either way. The port itself can't tell, as any
/// program may take a free one meanwhile.
fn holds(link: &Link, flag: &str, spec: &str) -> bool {
    let mut ask = Command::new(&link.program);
    ask.args(["-F", "/dev/null", "-S"])
        .arg(link.control.as_ref().expect("a link through a master"))
        .args(["-O", "cancel", flag, spec, &link.alias]);
    for (key, value) in &link.env {
        match value {
            Some(value) => ask.env(key, value),
            None => ask.env_remove(key),
        };
    }
    let answer = ask.fork_output().expect("run ssh -O cancel");
    let said = String::from_utf8_lossy(&answer.stderr);
    let has_none = said.contains("port not forwarded");
    assert!(
        has_none || (answer.status.success() && !said.contains("failed")),
        "the master didn't say whether it holds {flag} {spec}: {said}"
    );
    !has_none
}

/// The same forwards on ports that are free: spyc's master holds none of
/// them once the host is readied, so the user's own session still can.
#[test]
fn a_host_whose_ssh_config_forwards_free_ports_leaves_them_free() {
    let (local, dynamic) = (free(), free());
    let Some(mut far) = Far::start() else { return };
    let sshd = far.host.port();
    with_config(
        &mut far,
        &format!(
            "  LocalForward 127.0.0.1:{local} 127.0.0.1:{sshd}\n  \
             DynamicForward 127.0.0.1:{dynamic}\n"
        ),
    );
    let ready =
        connect_bounded(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    let (link, _) = far.hosts.connected(NAME).expect("the host readied");
    let mut held = vec![
        ("-L", format!("127.0.0.1:{local}:127.0.0.1:{sshd}")),
        ("-D", format!("127.0.0.1:{dynamic}")),
    ];
    held.retain(|(flag, spec)| holds(&link, flag, spec));
    assert!(
        held.is_empty(),
        "spyc's connection holds the user's forwards {held:?}"
    );
}

/// A forward asked of the master through `Link::forward_command`, an `-L`
/// to the far side's `sshd`, on a host whose entry in the user's ssh
/// configuration has a `LocalForward` of its own on a port taken: it
/// forwards (a connection to it hears `sshd`'s banner), and its cancel
/// takes it away. A link with no master's socket refuses to build one.
#[test]
fn a_forward_through_the_links_forward_command_forwards_and_is_cancelled() {
    let (_held, held) = taken();
    let Some(mut far) = Far::start() else { return };
    let sshd = far.host.port();
    with_config(
        &mut far,
        &format!("  LocalForward 127.0.0.1:{held} 127.0.0.1:{sshd}\n"),
    );
    let ready =
        connect_bounded(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    let (mut link, _) = far.hosts.connected(NAME).expect("the host readied");
    let port = free();
    let spec = format!("127.0.0.1:{port}:127.0.0.1:{sshd}");
    let asked = link
        .forward_command(ForwardRequest::Forward, ForwardSpec::Local(&spec))
        .expect("a link through a master")
        .fork_output()
        .expect("run ssh -O forward");
    assert!(
        asked.status.success(),
        "-O forward: {}",
        String::from_utf8_lossy(&asked.stderr)
    );
    let stream = TcpStream::connect(("127.0.0.1", port)).expect("the forward takes a connection");
    let mut banner = String::new();
    std::io::BufReader::new(&stream)
        .read_line(&mut banner)
        .expect("read through the forward");
    assert!(banner.starts_with("SSH-2.0-"), "sshd's banner: {banner:?}");
    drop(stream);
    let cancelled = link
        .forward_command(ForwardRequest::Cancel, ForwardSpec::Local(&spec))
        .expect("a link through a master")
        .fork_output()
        .expect("run ssh -O cancel");
    assert!(
        cancelled.status.success(),
        "-O cancel: {}",
        String::from_utf8_lossy(&cancelled.stderr)
    );
    let after = TcpStream::connect(("127.0.0.1", port));
    assert!(
        after.is_err(),
        "nothing takes a connection on {port} once cancelled"
    );
    link.control = None;
    let refused = link.forward_command(ForwardRequest::Forward, ForwardSpec::Local(&spec));
    assert!(
        refused.is_err(),
        "a link with no master's socket can't ask it to forward"
    );
}
