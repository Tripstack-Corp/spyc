//! spyc's connection to a host is compressed (#2833): asked for whatever the
//! user's ssh configuration says, unless the host has `compression = false`,
//! and never what keeps a host from being reached.

use super::ssh_host::Setup;
use super::{Far, NAME, connect_bounded, fork_lock, with_config};

/// Connect with `ssh` writing down what it does, and give the compression it
/// agreed on with the host, there and back, in its own words. The connection
/// is spyc's own: the harness's was made before, with no such log.
fn agreed(far: &mut Far) -> Vec<String> {
    let log = far.host.local_dir().join("ssh.log");
    far.ssh.args.extend(["-v".into(), "-E".into()]);
    far.ssh.args.push(log.clone().into_os_string());
    let ready =
        connect_bounded(far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "premise: a fresh host: {ready:?}");
    let said = std::fs::read_to_string(&log).expect("ssh's log");
    let kex = said.lines().filter(|l| l.contains("debug1: kex: "));
    let agreed: Vec<String> = kex
        .filter_map(|l| l.split_once("compression: "))
        .map(|(_, how)| how.trim().to_string())
        .collect();
    assert_eq!(agreed.len(), 2, "one connection, there and back: {said}");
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
