//! What an agent's tools read and reach in spyc's state directory is this
//! user's own: no context file that is a link or another user's is read, and
//! no socket another user bound, or one in a directory the trust check
//! refuses, is connected to.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// What of a context naming `/planted` the readers took from `ctx`.
fn planted_seen(ctx: &Path) -> Vec<&'static str> {
    let mut seen = Vec::new();
    if super::super::readers::search_root(ctx).starts_with("/planted") {
        seen.push("search_root");
    }
    if super::super::readers::read_cwd_from_context(ctx).starts_with("/planted") {
        seen.push("cwd");
    }
    if !super::super::readers::read_picks_from_context(ctx)
        .0
        .is_empty()
    {
        seen.push("picks");
    }
    if !super::super::readers::read_inventory_from_context(ctx).is_empty() {
        seen.push("inventory");
    }
    if super::super::readers::read_context_or_empty(ctx).contains("/planted") {
        seen.push("get_spyc_context");
    }
    seen
}

/// The context file an agent's tools read is this user's own: one that is a
/// link, or another user's, names no directory, pick or inventory item.
#[test]
fn a_context_file_that_is_a_link_or_another_users_is_never_read() {
    let tmp = tempfile::tempdir().unwrap();
    let planted = tmp.path().join("planted.json");
    let ctx = serde_json::json!({
        "root": "/planted",
        "cwd": "/planted",
        "search_root": "/planted",
        "project_home": "/planted",
        "picks": ["/planted/a"],
        "inventory": ["/planted/b"],
    });
    std::fs::write(&planted, ctx.to_string()).unwrap();
    std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o600)).unwrap();
    let ctx_path = crate::context::context_path(tmp.path());
    std::os::unix::fs::symlink(&planted, &ctx_path).unwrap();
    assert_eq!(
        planted_seen(&ctx_path),
        [] as [&str; 0],
        "the context was read through a link"
    );
    std::fs::remove_file(&ctx_path).unwrap();
    std::fs::rename(&planted, &ctx_path).unwrap();
    assert_eq!(
        planted_seen(&ctx_path).len(),
        5,
        "premise: this user's context is read"
    );
    let other = rustix::process::getuid().as_raw() + 1;
    assert_eq!(
        crate::state::private::as_uid(other, || planted_seen(&ctx_path)),
        [] as [&str; 0],
        "another user's context was read"
    );
}

/// Start the MCP server with its state in `root`, doing `as_bound` at the moment
/// its socket is bound: that socket's path.
fn bound(root: &Path, as_bound: impl FnOnce() + 'static) -> std::path::PathBuf {
    crate::state::with_state_root(root, || {
        super::super::server::AS_BOUND.set(Some(Box::new(as_bound)));
        let (tx, _rx) = std::sync::mpsc::channel();
        super::super::start_socket_server(root.join("ctx"), root, tx).expect("it binds");
        super::super::socket_path().expect("it has a state directory")
    })
}

fn mode(path: &Path) -> u32 {
    let meta = path.symlink_metadata().expect("its mode");
    meta.permissions().mode() & 0o777
}

/// The umask is the whole process's: a file that another thread makes as the MCP
/// socket is bound has the mode it has at any other time (#2886).
#[test]
fn a_file_made_as_the_socket_is_bound_has_its_usual_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let (before, during) = (tmp.path().join("before"), tmp.path().join("during"));
    std::fs::write(&before, "").unwrap();
    let made = during.clone();
    bound(&tmp.path().join("spyc"), move || {
        std::thread::spawn(move || std::fs::write(made, "").unwrap())
            .join()
            .unwrap();
    });
    assert_eq!(
        format!("{:o}", mode(&during)),
        format!("{:o}", mode(&before)),
        "a file's mode, made during the bind and before it"
    );
}

/// The MCP socket is never open to another user, at whatever umask this process
/// has (`state::private_tests` runs it at each): as it is bound no other user can
/// enter its directory, and its own mode is `0600` once it is served.
#[test]
fn the_mcp_socket_is_this_users_alone_from_its_bind_on() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let (dir, (said, seen)) = (root.clone(), std::sync::mpsc::channel());
    let sock = bound(&root, move || said.send(mode(&dir)).unwrap());
    assert_eq!(sock.parent(), Some(&*root), "premise: where it is");
    let at_its_bind = seen.recv().expect("premise: it was bound");
    assert_eq!(format!("{at_its_bind:o}"), "700", "its directory's mode");
    assert_eq!(format!("{:o}", mode(&sock)), "600", "its own mode");
}

/// An MCP socket whose mode can't be set serves nobody, and isn't left where it
/// was bound: an agent would take it for the socket of a busy spyc.
#[test]
fn a_socket_whose_mode_cant_be_set_is_neither_served_nor_left() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, aside) = (tmp.path().join("spyc"), tmp.path().join("aside"));
    crate::state::with_state_root(&root, || {
        let sock = super::super::socket_path().expect("it has a state directory");
        let (at, to) = (sock.clone(), aside.clone());
        // A link that leads nowhere has no mode to set.
        super::super::server::AS_BOUND.set(Some(Box::new(move || {
            std::fs::rename(&at, &to).unwrap();
            std::os::unix::fs::symlink(at.with_extension("gone"), &at).unwrap();
        })));
        let start = || {
            let (tx, _rx) = std::sync::mpsc::channel();
            super::super::start_socket_server(root.join("ctx"), &root, tx)
        };
        assert!(start().is_err(), "it serves at a mode nobody set");
        assert!(
            std::os::unix::net::UnixStream::connect(&aside).is_err(),
            "the socket it bound is listened at"
        );
        assert!(sock.symlink_metadata().is_err(), "what it bound is left");
        start().expect("the next start binds");
        assert!(reached(&sock), "the next start's socket is reached");
    });
}

/// What an agent's `spyc --mcp` and status hook reach of the socket at
/// `sock`, the way they reach the socket their pane names.
fn reached(sock: &Path) -> bool {
    super::super::report_stream(&sock.to_string_lossy(), None, Path::new("/"), None).is_some()
}

/// An MCP socket in a directory other users can reach, or named through a
/// link, is never connected to: whoever could put it there could answer as
/// spyc.
#[test]
fn a_socket_in_a_directory_open_to_others_or_through_a_link_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let open = tmp.path().join("open");
    std::fs::create_dir(&open).unwrap();
    let sock = open.join("mcp-1.sock");
    let _listening = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        !reached(&sock),
        "connected to a socket in a directory open to others"
    );
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(reached(&sock), "premise: this user's own socket is reached");
    let linked = open.join("mcp-2.sock");
    std::os::unix::fs::symlink(&sock, &linked).unwrap();
    assert!(!reached(&linked), "connected to a socket through a link");
}

/// A program running as another user listening at `sock` through perl,
/// until its standard input closes; ready once it says so in `ready`.
fn listen_as_nobody(sock: &Path, ready: &Path) -> std::process::Child {
    use crate::fork_lock::Fork;
    let script = "use IO::Socket::UNIX; \
                  my $s = IO::Socket::UNIX->new(Type => SOCK_STREAM(), Local => $ARGV[0], \
                  Listen => 5) or die \"bind: $!\"; \
                  open(my $r, '>', $ARGV[1]) or die \"ready: $!\"; close $r; <STDIN>;";
    let child = std::process::Command::new("setpriv")
        .args([
            "--reuid=65534",
            "--regid=65534",
            "--clear-groups",
            "perl",
            "-e",
        ])
        .arg(script)
        .arg(sock)
        .arg(ready)
        .stdin(std::process::Stdio::piped())
        .fork_spawn()
        .expect("setpriv and perl run");
    crate::patience::until(
        "the second user's program to listen",
        std::time::Duration::from_millis(10),
        || ready.symlink_metadata().is_ok(),
    );
    child
}

/// A socket a second user bound at the path an agent's pane names is never
/// connected to: not in a directory open to others, not as that user's file
/// in this user's own directory whoever listens behind it, and not while that
/// user's program listens behind a file of this user's. Root stands in for the user, since only
/// root can act as a second one; the container's root run runs it.
#[test]
#[ignore = "needs root, to bind as a second user: the Linux container's root run"]
fn a_socket_a_second_user_bound_is_refused() {
    assert_eq!(
        rustix::process::getuid().as_raw(),
        0,
        "run as root, which binds as a second user"
    );
    let dir = std::env::temp_dir().join(format!("spyc-sock-{}", uuid::Uuid::now_v7().simple()));
    std::fs::create_dir(&dir).unwrap();
    let _gone = std::mem::DropGuard::new((), |()| {
        let _ = std::fs::remove_dir_all(&dir);
    });
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    let sock = dir.join("mcp-1.sock");
    let mut theirs = listen_as_nobody(&sock, &dir.join("ready"));
    let _ends = std::mem::DropGuard::new((), |()| {
        drop(theirs.stdin.take());
        let _ = theirs.kill();
        let _ = theirs.wait();
    });
    assert!(
        !reached(&sock),
        "connected to a second user's socket in a directory open to others"
    );
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        !reached(&sock),
        "connected to a socket a second user owns in this user's directory"
    );
    std::os::unix::fs::lchown(&sock, Some(0), Some(0)).unwrap();
    assert!(
        !reached(&sock),
        "connected to a second user's program behind a socket file of this user's"
    );
    let ours = dir.join("mcp-2.sock");
    let _listening = std::os::unix::net::UnixListener::bind(&ours).unwrap();
    std::os::unix::fs::lchown(&ours, Some(65534), Some(65534)).unwrap();
    assert!(
        !reached(&ours),
        "connected to a socket file a second user owns, with this user listening behind it"
    );
    std::os::unix::fs::lchown(&ours, Some(0), Some(0)).unwrap();
    assert!(reached(&ours), "premise: this user's own socket is reached");
}
