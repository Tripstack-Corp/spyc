//! The MCP wire format: messages framed by a `Content-Length` header, as LSP
//! frames them, and the JSON-RPC replies written in it.

use std::io::{self, BufRead, Read as _, Write};

use serde_json::{Value, json};

/// A tool's answer, cleaned on its way out ([`super::answer`]).
pub(super) fn send_tool_result(w: &mut impl Write, id: &Value, text: &str) -> io::Result<()> {
    send_tool_text(w, id, &super::answer::cleaned(text), Text::Answer)
}

/// A tool's error, cleaned on its way out ([`super::answer`]).
pub(super) fn send_tool_error(w: &mut impl Write, id: &Value, text: &str) -> io::Result<()> {
    send_tool_text(w, id, &super::answer::cleaned(text), Text::Error)
}

/// The bytes of a file an agent asked to read, as they are:
/// `get_file_content`'s text and `git_diff`'s patch. Nothing else goes out
/// uncleaned (`mcp_answer_guard`).
pub(super) fn send_file_bytes(w: &mut impl Write, id: &Value, text: &str) -> io::Result<()> {
    send_tool_text(w, id, text, Text::File)
}

/// What a tool's text is.
enum Text {
    Answer,
    Error,
    /// A file's own bytes.
    File,
}

fn send_tool_text(w: &mut impl Write, id: &Value, text: &str, what: Text) -> io::Result<()> {
    let content = json!([{"type": "text", "text": text}]);
    match what {
        Text::Answer => send_result(w, id, json!({"content": content})),
        Text::Error => send_result(w, id, json!({"isError": true, "content": content})),
        Text::File => send_as_is(w, id, &json!({"content": content})),
    }
}

/// Stop a test or a debug build whose answer carries text the cleaner never
/// saw ([`super::answer::uncleaned`], #2005): the source guard
/// (`mcp_answer_guard`) can't read what a write carries.
#[cfg(any(test, debug_assertions))]
fn stop_on_uncleaned(answer: &Value) {
    if let Some(raw) = super::answer::uncleaned(answer) {
        panic!("uncleaned text in an MCP answer: {raw:?}");
    }
}

#[cfg(not(any(test, debug_assertions)))]
const fn stop_on_uncleaned(_: &Value) {}

/// Upper bound on a single MCP message body. The header's `Content-Length`
/// is untrusted; we refuse anything larger rather than pre-allocate it.
const MAX_LSP_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// The longest header a message may have, its lines together.
const MAX_LSP_HEADER_BYTES: u64 = 8 * 1024;

pub(super) fn read_lsp_message(reader: &mut impl BufRead) -> io::Result<String> {
    read_lsp_message_within(reader, MAX_LSP_MESSAGE_BYTES)
}

/// The next message, its body no longer than `most`.
pub(super) fn read_lsp_message_within(
    reader: &mut impl BufRead,
    most: usize,
) -> io::Result<String> {
    let mut content_length: Option<usize> = None;
    let mut header = String::new();
    let mut lines = reader.by_ref().take(MAX_LSP_HEADER_BYTES);
    loop {
        header.clear();
        let n = lines.read_line(&mut header)?;
        if lines.limit() == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("a header over {MAX_LSP_HEADER_BYTES} bytes"),
            ));
        }
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "stdin closed"));
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        // A "header" line that's actually a JSON body (and we haven't seen a
        // Content-Length yet) means the sender didn't frame the message. Flag
        // it as malformed rather than consuming lines until EOF and dropping it
        // silently — that silent drop is exactly what hid the bare-newline
        // report-status reporter. (Valid frames only reach here with header
        // lines + a blank terminator; the JSON body is read by byte count.)
        if content_length.is_none() && (trimmed.starts_with('{') || trimmed.starts_with('[')) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unframed message: JSON body with no Content-Length header",
            ));
        }
        if let Some(val) = trimmed.strip_prefix("Content-Length:") {
            content_length = val.trim().parse().ok();
        }
    }

    let len = content_length
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length"))?;
    // Cap the declared length before allocating: `len` is attacker/garbage
    // controlled, so `vec![0u8; len]` for a multi-GB Content-Length would
    // abort the whole process on allocation failure. 64 MiB is far above any
    // real MCP message (tool args / file slices) but small enough to refuse.
    if len > most {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Content-Length {len} exceeds {most}-byte cap"),
        ));
    }

    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub(super) fn send_message(w: &mut impl Write, body: &str) -> io::Result<()> {
    write!(w, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    w.flush()
}

/// A JSON-RPC result, every string in it spyc's own or cleaned.
#[allow(clippy::needless_pass_by_value)] // Each caller builds it for this.
pub(super) fn send_result(w: &mut impl Write, id: &Value, result: Value) -> io::Result<()> {
    stop_on_uncleaned(&result);
    send_as_is(w, id, &result)
}

/// A JSON-RPC result no agent reads as spyc's words: a file's bytes, or an
/// answer to another spyc, which cleans what it shows.
pub(super) fn send_as_is(w: &mut impl Write, id: &Value, result: &Value) -> io::Result<()> {
    let msg = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    });
    send_message(w, &msg.to_string())
}

/// A JSON-RPC error, its message cleaned on its way out ([`super::answer`]).
pub(super) fn send_error(
    w: &mut impl Write,
    id: Value,
    code: i32,
    message: &str,
) -> io::Result<()> {
    let msg = json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": super::answer::cleaned(message)
        }
    });
    stop_on_uncleaned(&msg["error"]);
    send_message(w, &msg.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn read_lsp_message_reads_framed_body() {
        let mut c = Cursor::new(b"Content-Length: 5\r\n\r\nhello".to_vec());
        assert_eq!(read_lsp_message(&mut c).unwrap(), "hello");
    }

    // Regression: the `--report-status` hook reporter wrote a BARE
    // newline-delimited JSON line, which the socket server (Content-Length
    // framed) silently dropped — so hook-driven status never reached spyc.
    // The reporter must frame via `send_message` so `read_lsp_message` reads it
    // back; a bare line must NOT parse (that was the bug).
    #[test]
    fn report_status_framing_round_trips_but_a_bare_line_does_not() {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"report_status","arguments":{"status":"blocked"}}}"#;
        let mut framed = Vec::new();
        send_message(&mut framed, body).unwrap();
        assert_eq!(
            read_lsp_message(&mut Cursor::new(framed)).unwrap(),
            body,
            "send_message framing must round-trip through the socket reader"
        );
        // The old reporter's output: bare JSON + '\n', no Content-Length header.
        let mut bare = Cursor::new(format!("{body}\n").into_bytes());
        let err = read_lsp_message(&mut bare).unwrap_err();
        // Reported as InvalidData ("unframed"), NOT a silent EOF — so the socket
        // server can warn the user instead of dropping it unnoticed.
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("unframed"), "got {err}");
    }

    /// #2005: a test or a debug build stops on an answer that carries text
    /// spyc's cleaner never saw, whatever wrote it: a result's own string or
    /// key, one inside the JSON a tool or a resource answers as text. What
    /// the source guard can't read of a write, this reads.
    #[test]
    fn an_answer_holding_uncleaned_text_stops_a_test_build() {
        let raw = "a\u{202e}b";
        let in_json = json!([{"name": raw}]).to_string();
        for result in [
            json!({"name": raw}),
            json!({"deep": [[raw]]}),
            json!({raw: 1}),
            json!({"name": "a\u{1b}b"}),
            json!({"content": [{"type": "text", "text": raw}]}),
            json!({"content": [{"type": "text", "text": in_json}]}),
            json!({"contents": [{"text": json!({"cwd": "a\u{1b}b"}).to_string()}]}),
        ] {
            let sent = std::panic::catch_unwind(|| {
                let _ = send_result(&mut Vec::new(), &json!(1), result.clone());
            });
            let why = sent.expect_err(&format!("{result} went out"));
            let why = why.downcast_ref::<String>().expect("a message");
            assert!(why.contains("uncleaned"), "{why}");
        }
    }

    /// Its other side: what an answer carries clean goes out, and so do a
    /// file's bytes as they are, line breaks and tabs, and a string that
    /// is JSON itself, which an agent reads as text.
    #[test]
    fn a_clean_answer_and_a_files_bytes_go_out() {
        let mut out = Vec::new();
        let json_text = json!({"a": "\u{1b}"}).to_string();
        for text in ["a\u{202e}b", "one\n\ttwo\n", json_text.as_str()] {
            let hit = json!([{"text": text, "path": text}]).to_string();
            send_tool_result(&mut out, &json!(1), &hit).unwrap();
            send_tool_result(&mut out, &json!(1), text).unwrap();
            send_tool_error(&mut out, &json!("i\u{202e}d"), text).unwrap();
            send_error(&mut out, json!(1), -32000, text).unwrap();
        }
        assert!(!String::from_utf8(out).unwrap().contains("a\u{202e}b"));
        let mut file = Vec::new();
        send_file_bytes(&mut file, &json!(1), "a\u{202e}b").unwrap();
        assert!(String::from_utf8(file).unwrap().contains("a\u{202e}b"));
    }

    #[test]
    fn read_lsp_message_rejects_oversized_content_length() {
        // A hostile/garbage header must not trigger a multi-GB allocation;
        // it errors before `vec![0u8; len]`.
        let header = format!("Content-Length: {}\r\n\r\n", u64::from(u32::MAX) * 16);
        let mut c = Cursor::new(header.into_bytes());
        let err = read_lsp_message(&mut c).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeds"));
    }
}
