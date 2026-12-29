//! spyc's connection to a host is compressed (#2833): asked for whatever the
//! user's ssh configuration says, unless the host has `compression = false`,
//! and never what keeps a host from being reached.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::ssh_host::Setup;
use super::{Far, NAME, Patience, connect_bounded, fork_lock, with_config};

/// Have every `ssh` of spyc's write down what it does, in the file given back.
fn keep_log(far: &mut Far) -> PathBuf {
    let log = far.host.local_dir().join("ssh.log");
    far.ssh.args.extend(["-v".into(), "-E".into()]);
    far.ssh.args.push(log.clone().into_os_string());
    log
}

/// The compression each connection in `log` agreed on with the host, there and
/// back, in ssh's own words.
fn agreed_in(log: &Path) -> Vec<String> {
    let said = std::fs::read_to_string(log).expect("ssh's log");
    said.lines()
        .filter(|l| l.contains("debug1: kex: "))
        .filter_map(|l| l.split_once("compression: "))
        .map(|(_, how)| how.trim().to_string())
        .collect()
}

/// Connect, and give what was agreed. The connection is spyc's own: the
/// harness's was made before, with no such log.
fn agreed(far: &mut Far) -> Vec<String> {
    let log = keep_log(far);
    let ready =
        connect_bounded(far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "premise: a fresh host: {ready:?}");
    let agreed = agreed_in(&log);
    assert_eq!(agreed.len(), 2, "one connection, there and back");
    agreed
}

const ZLIB: [&str; 2] = ["zlib@openssh.com"; 2];
const NONE: [&str; 2] = ["none"; 2];

/// The connection is compressed both ways, over a `Compression no` of the
/// user's own.
#[test]
fn the_connection_is_compressed_whatever_the_users_configuration_says() {
    for lines in ["", "  Compression no\n"] {
        let Some(mut far) = Far::start() else { return };
        with_config(&mut far, lines);
        assert_eq!(agreed(&mut far), ZLIB, "with {lines:?}");
    }
}

/// With compression turned off for the host, the user's configuration decides.
#[test]
fn compression_turned_off_leaves_it_to_the_users_configuration() {
    for (lines, wanted) in [("", NONE), ("  Compression yes\n", ZLIB)] {
        let Some(mut far) = Far::start() else { return };
        with_config(&mut far, lines);
        far.ssh.compression = false;
        assert_eq!(agreed(&mut far), wanted, "with {lines:?}");
    }
}

/// A connection that is up stays as it was made when the setting changes, and
/// the next one goes by the new value.
#[test]
fn a_changed_setting_holds_from_the_next_connection() {
    let Some(mut far) = Far::start() else { return };
    assert_eq!(agreed(&mut far), ZLIB, "premise");
    let log = far.host.local_dir().join("ssh.log");
    far.ssh.compression = false;
    connect_bounded(&far).unwrap_or_else(|f| panic!("again: {f}"));
    assert_eq!(agreed_in(&log), ZLIB, "the one that is up");
    far.host.kill_link();
    let mut patience = Patience::new("spyc's master to end with its link");
    while far.hosts.connected(NAME).is_some() {
        patience.tick(|| far.host.said());
        std::thread::sleep(Duration::from_millis(20));
    }
    connect_bounded(&far).unwrap_or_else(|f| panic!("after the link: {f}"));
    assert_eq!(agreed_in(&log)[2..], NONE, "the next one");
}

/// A host that refuses compression is readied without it.
#[test]
fn a_host_that_refuses_compression_is_readied() {
    let setup = Setup {
        refuses_compression: true,
        ..Setup::default()
    };
    let Some(mut far) = Far::start_set_up(&setup) else {
        return;
    };
    assert_eq!(agreed(&mut far), NONE);
}

/// An `ssh` built without zlib ends at `Compression=yes`, saying it is an
/// option it doesn't support: the host is readied without it, and the other
/// options such an `ssh` knows are kept.
#[test]
fn an_ssh_that_refuses_compression_connects() {
    let Some(mut far) = Far::start() else { return };
    let without = far.host.local_dir().join("ssh-without-zlib");
    let real = std::mem::replace(&mut far.ssh.program, without);
    fork_lock::write_program(
        &far.ssh.program,
        format!(
            "#!/bin/sh\n\
             case \" $* \" in *' Compression=yes '*)\n\
             echo 'command-line line 0: unsupported option \"yes\".' >&2\n\
             exit 255;;\n\
             esac\n\
             exec '{}' \"$@\"\n",
            real.display()
        ),
    )
    .expect("an ssh without zlib");
    assert_eq!(agreed(&mut far), NONE);
    let (link, _) = far.hosts.connected(NAME).expect("the host readied");
    assert!(
        link.args.iter().any(|a| a == "ForkAfterAuthentication=no"),
        "what it knows is kept: {:?}",
        link.args
    );
}
