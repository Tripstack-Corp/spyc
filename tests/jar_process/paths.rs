//! #1720: a path that isn't UTF-8 at each place a jar takes or gives one.
//! The start takes the socket's path and the program's directory as bytes,
//! the blob carries them as bytes, and `describe`, whose values are text,
//! gives them with each byte that isn't UTF-8 replaced. A jar in such a
//! directory is tested on Linux only: macOS's file systems refuse the name.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

#[cfg(target_os = "linux")]
use super::upgrade::assert_program_survives;
use super::*;

/// `café` in Latin-1: a byte no UTF-8 text has there.
const NOT_UTF8: &[u8] = b"caf\xe9";

/// A jar whose socket and program's directory are both in a directory named
/// [`NOT_UTF8`], running `argv`.
#[cfg(target_os = "linux")]
fn placed_in_latin1(argv: &[&str]) -> Jar {
    let name = PathBuf::from(OsStr::from_bytes(NOT_UTF8));
    Jar::start_placed(
        Placed {
            socket: Some(name.join("j.sock")),
            cwd: Some(name),
        },
        argv,
    )
}

/// The start: the jar binds its socket and starts its program in the
/// directory it was given, byte for byte. `describe` answers, its `cwd`
/// the directory with the byte that isn't UTF-8 replaced.
#[cfg(target_os = "linux")]
#[test]
fn a_jar_in_a_directory_that_isnt_utf8_starts_its_program_there() {
    let mut jar = placed_in_latin1(&sh("pwd > ../where; exec cat"));
    let mut owner = jar.connect(Role::Owner);
    let cwd = jar.dir.path().join(OsStr::from_bytes(NOT_UTF8));
    let where_ = jar.dir.path().join("where");
    eventually("the program to say where it runs", || {
        std::fs::read(&where_).is_ok_and(|b| b.ends_with(b"\n"))
    });
    let said = std::fs::read(&where_).expect("where the program runs");
    assert_eq!(
        &said[..said.len() - 1],
        cwd.as_os_str().as_bytes(),
        "the program runs in the directory the start named"
    );
    let fields = describe_within(&jar.socket).expect("a jar there describes itself");
    assert_eq!(field(&fields, "cwd"), cwd.to_string_lossy());
    assert_eq!(field(&fields, "id"), "j");
    assert_ne!(field(&fields, "program_pid"), "0");
    owner.send(&Msg::Ping { n: 1 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 1 }));
}

/// Upgrade a jar placed by `placed`, running [`counter`], and see the new
/// image keep its program's directory and its program.
#[cfg(target_os = "linux")]
fn upgrades_placed(placed: Placed, what: &str) {
    let mut jar = Jar::start_placed(placed, &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let upgraded = upgrade(&jar, &mut owner);
    assert!(upgraded.is_ok(), "{what}: the jar upgrades: {upgraded:?}");
    let fields = describe_within(&jar.socket).expect("the new image describes itself");
    assert_eq!(
        field(&fields, "cwd"),
        jar.dir
            .path()
            .join(OsStr::from_bytes(NOT_UTF8))
            .to_string_lossy(),
        "{what}: the new image has the program's directory"
    );
    assert_program_survives(&mut jar, owner, what);
}

/// The blob: a jar whose program runs in a directory that isn't UTF-8
/// still upgrades, its program running on. A new image that reads the
/// directory in the blob as UTF-8 refuses every upgrade of such a jar
/// (reason 6) for as long as its program runs, which nothing else can end.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "red until #1720: the new image reads the program's directory in the blob as UTF-8"]
fn a_jar_whose_program_runs_in_a_directory_that_isnt_utf8_upgrades() {
    upgrades_placed(
        Placed {
            socket: None,
            cwd: Some(PathBuf::from(OsStr::from_bytes(NOT_UTF8))),
        },
        "the program's directory",
    );
}

/// The blob and the command lines: a jar whose socket is in a directory
/// that isn't UTF-8 still upgrades. Its copy of the new binary is made
/// beside the socket, so the validator and the holder run from a path that
/// isn't UTF-8 either, their `argv[0]`: a binary that reads its arguments
/// as UTF-8 panics before it reads the blob.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "red until #1720: the new binary reads its argv[0], and the blob's socket, as UTF-8"]
fn a_jar_whose_socket_is_in_a_directory_that_isnt_utf8_upgrades() {
    let name = PathBuf::from(OsStr::from_bytes(NOT_UTF8));
    upgrades_placed(
        Placed {
            socket: Some(name.join("j.sock")),
            cwd: Some(name),
        },
        "the socket's directory",
    );
}

/// The command lines: `spyc-jar describe`, `attach` and `upgrade` take a
/// socket's path as an argument. One that isn't UTF-8 is a path like any
/// other, and with no jar there each says it can't reach one and exits 1,
/// never panicking (101) as it reads its arguments.
#[test]
#[ignore = "red until #1720: spyc-jar's subcommands read their arguments as UTF-8"]
fn a_command_naming_a_socket_that_isnt_utf8_fails_as_for_any_other_path() {
    let dir = socket_dir();
    let socket = dir.path().join(OsStr::from_bytes(NOT_UTF8)).join("j.sock");
    let token = dir.path().join("token");
    std::fs::write(&token, TOKEN).expect("a token file");
    let commands: [&[&OsStr]; 3] = [
        &[OsStr::new("describe"), socket.as_os_str()],
        &[OsStr::new("attach"), socket.as_os_str(), token.as_os_str()],
        &[
            OsStr::new("upgrade"),
            socket.as_os_str(),
            token.as_os_str(),
            OsStr::new("/usr/bin/true"),
        ],
    ];
    for args in commands {
        let out = Command::new(env!("CARGO_BIN_EXE_spyc-jar"))
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("run spyc-jar");
        assert_eq!(
            out.status.code(),
            Some(1),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
