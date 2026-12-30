//! A spyc runs only a message it has all of: what the proxy counts on when it
//! sends one on (`mcp::follow`, `Upstream::end`).

use std::io::Write as _;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

use super::*;
use crate::mcp_cmd::McpRequest;

/// The connection ends after each byte of a call in turn: the server runs it
/// only when the last one came too.
#[test]
fn a_call_the_connection_ended_in_never_runs() {
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": "create_worktree", "arguments": {"branch": "b"}}});
    let mut framed = Vec::new();
    send_message(&mut framed, &call.to_string()).unwrap();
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
