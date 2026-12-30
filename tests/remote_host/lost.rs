//! What a connect says when its connection goes half way: why, in the words of
//! the `ssh` that held it. The one that ran the step through it has none.

use super::ssh_host::SshHost;
use super::{Far, connect_through};

/// A connect whose connection `fault` ends with a push half sent: what it says.
fn said_of_a_push(far: &mut Far, fault: impl FnOnce(&mut SshHost)) -> String {
    // The one `cat` of a push names no file; the steps before it name theirs.
    let push = "[ $# -eq 0 ] || exec /bin/cat \"$@\"; head -c 65536 || exit 1";
    let held = far.host.hold_far("cat", push);
    let got = connect_through(far, &held, fault);
    held.go();
    match got {
        Err(failure) => failure.to_string(),
        Ok(ready) => panic!("it went on: {ready:?}\n{}", far.host.said()),
    }
}

const SENDING: &str = "the connection was lost while sending spyc's build: ";

/// A host that stopped answering.
#[test]
fn a_connection_given_up_on_a_silent_host_says_that() {
    let Some(mut far) = Far::start() else { return };
    far.give_up_soon();
    let mut stall = None;
    let said = said_of_a_push(&mut far, |host| stall = Some(host.stall_link()));
    drop(stall);
    let why = said.strip_prefix(SENDING);
    assert!(
        why.is_some_and(|why| why.starts_with("Timeout, server ")),
        "{said:?}"
    );
}

/// A host that hung up, its address left out.
#[test]
fn a_connection_the_host_closed_says_that() {
    let Some(mut far) = Far::start() else { return };
    let said = said_of_a_push(&mut far, SshHost::kill_link);
    let why = said.strip_prefix(SENDING);
    assert!(
        why.is_some_and(|why| ["closed by remote host", "reset by peer"]
            .iter()
            .any(|w| why.contains(w))),
        "{said:?}"
    );
    assert!(!said.contains("127.0.0.1"), "{said:?}");
}

/// A host that ended the command alone, for want of memory say.
#[test]
fn a_command_the_host_ended_is_no_lost_connection() {
    let Some(far) = Far::start() else { return };
    let push = "[ $# -eq 0 ] || exec /bin/cat \"$@\"; kill -9 $PPID; exit 1";
    let _held = far.host.hold_far("cat", push);
    let before = far.host.connections();
    let said = far.connect().expect_err("its push was ended").to_string();
    let whole =
        "the host ended spyc's command while sending spyc's build, though the connection stands";
    assert_eq!(said, whole, "{}", far.host.said());
    assert_eq!(far.host.connections(), before + 1, "it stands");
}
