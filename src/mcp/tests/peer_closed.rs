//! A socket whose peer closed it before spyc set a timeout on it (#1940).
//! macOS refuses the timeout then, with `EINVAL`, where Linux takes it, so
//! each test runs in a process of its own whose `SPYC_JAR_TIMEOUT_FAULT`
//! refuses it so on either.

use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::super::request_on;
use super::super::server::proxy_following;
use super::*;
use crate::fork_lock::Fork;

const FAULT: &str = "SPYC_JAR_TIMEOUT_FAULT";

/// Whether this process has the fault; when it hasn't, run `test` again in
/// one that has, and pass or fail as it does.
fn with_the_fault(test: &str) -> bool {
    if std::env::var_os(FAULT).is_some() {
        return true;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("mcp::tests::peer_closed::{test}"),
            "--test-threads=1",
        ])
        .env(FAULT, "peer-closed")
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    false
}

/// A connection whose far end has closed.
fn closed() -> UnixStream {
    UnixStream::pair().expect("a socket pair").0
}

/// The first spyc closes the connection as it takes it, quitting as the agent
/// starts: the proxy runs on and answers the agent, rather than exiting with
/// "Invalid argument" and leaving it without spyc's tools.
#[test]
fn a_proxy_whose_first_spyc_closes_at_once_still_answers_its_agent() {
    if !with_the_fault("a_proxy_whose_first_spyc_closes_at_once_still_answers_its_agent") {
        return;
    }
    let ask = |id: u64, method: &str| {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {}}).to_string() + "\n"
    };
    let mut said = Vec::new();
    proxy_following(
        Cursor::new(ask(1, "initialize") + &ask(2, "tools/list")),
        &mut said,
        closed(),
        (None, None, None),
        Duration::from_secs(1),
    )
    .expect("the proxy exited instead of answering");
    let said = String::from_utf8(said).expect("the answers are text");
    let ids: Vec<Value> = said
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).expect("an answer is JSON")["id"].clone())
        .collect();
    assert_eq!(ids, [json!(1), json!(2)], "{said}");
}

/// A control request to a spyc that closed the connection says what it was
/// sending, never a bare "Invalid argument".
#[test]
fn a_control_request_to_a_spyc_that_closed_says_what_it_asked() {
    if !with_the_fault("a_control_request_to_a_spyc_that_closed_says_what_it_asked") {
        return;
    }
    let e = request_on(closed(), "spyc/holds", &Value::Null, Duration::from_secs(1))
        .expect_err("a closed connection answered");
    let said = format!("{e:#}");
    assert!(
        said.contains("send spyc spyc/holds") && !said.contains("Invalid argument"),
        "{said}"
    );
}

/// Only the refusal a closed peer brings is passed over: any other is still
/// said, as a read or write with no timeout set could wait without end.
#[test]
fn a_timeout_refused_for_another_reason_is_still_an_error() {
    use spyc_jar::client::{Timeout, set_timeout_unless_closed};
    let (ours, _theirs) = UnixStream::pair().expect("a socket pair");
    for which in [Timeout::Read, Timeout::Write] {
        // The standard library refuses a timeout of nothing.
        let e = set_timeout_unless_closed(&ours, which, Duration::ZERO)
            .expect_err("a refused timeout was passed over");
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
        set_timeout_unless_closed(&ours, which, Duration::from_secs(1)).expect("a timeout set");
    }
}
