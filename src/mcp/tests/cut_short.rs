//! A spyc runs only a message it has all of: what the proxy counts on when it
//! sends one on (`mcp::follow`, `Upstream::end`). And it sees the end of each
//! connection, whenever it comes.

use std::io::Write as _;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

use super::super::test_support::{framed, read_byte_by_byte};
use super::*;
use crate::mcp_cmd::McpRequest;

/// The connection ends after each byte of a call in turn: the server runs it
/// only when the last one came too.
#[test]
fn a_call_the_connection_ended_in_never_runs() {
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": "create_worktree", "arguments": {"branch": "b"}}});
    let framed = framed(&call.to_string());
    for had in 0..=framed.len() {
        let (mut agent, server) = UnixStream::pair().unwrap();
        let (tx, commands) = mpsc::channel::<McpRequest>();
        std::thread::spawn(move || {
            let _ = handle_socket_connection(server, Path::new("/tmp"), &tx);
        });
        agent.write_all(&framed[..had]).unwrap();
        agent.shutdown(Shutdown::Write).unwrap();
        // It ends with the server's thread.
        let ran = (commands.iter())
            .filter(|r| matches!(r.command, McpCommand::CreateWorktree { .. }))
            .count();
        assert_eq!(ran, usize::from(had == framed.len()), "{had} bytes");
    }
}

/// On macOS a read that waits as the agent's proxy shuts its side can miss
/// that end, and the connection's thread then waits for good. So the server
/// waits in no read: one made with nothing there fails here, and the
/// connection would close on it.
#[test]
fn the_server_waits_for_its_agent_in_no_read() {
    let (mut agent, server) = UnixStream::pair().unwrap();
    let same = server.try_clone().unwrap();
    let (tx, _commands) = mpsc::channel::<McpRequest>();
    let serving = std::thread::spawn(move || {
        let _ = handle_socket_connection(server, Path::new("/tmp"), &tx);
    });
    let ping = json!({"jsonrpc": "2.0", "id": 7, "method": "ping"});
    let given_up = || serving.is_finished();
    read_byte_by_byte(&mut agent, &same, &framed(&ping.to_string()), given_up);
    drop(same);
    let answer = read_lsp_message(&mut io::BufReader::new(&agent));
    drop(agent);
    serving.join().unwrap();
    let answer = answer.expect("an agent still there was given up on");
    assert!(answer.contains(r#""id":7"#), "{answer}");
}

/// The agent's side ends as the server's thread comes to wait for it, at ever
/// other moments: the thread sees each end, the connection still open there.
#[test]
fn every_end_of_an_agents_side_is_seen() {
    for round in 0..10_000_u32 {
        let (agent, server) = UnixStream::pair().unwrap();
        let (tx, _commands) = mpsc::channel::<McpRequest>();
        let serving = std::thread::spawn(move || {
            let _ = handle_socket_connection(server, Path::new("/tmp"), &tx);
        });
        for _ in 0..round % 500 {
            std::hint::spin_loop();
        }
        agent.shutdown(Shutdown::Write).unwrap();
        let pause = std::time::Duration::from_micros(50);
        crate::patience::until("the server to see the end", pause, || serving.is_finished());
    }
}
