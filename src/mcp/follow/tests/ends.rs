//! The end of a spyc's side of the connection, as the proxy's reader of it
//! hears it. On macOS a read that waits as the spyc shuts its side can miss
//! that end, and the agent's calls then go to a spyc that answers none.

// The guards that tell test files from production read this, not the
// inline `mod tests` that declares the module.
#![cfg(test)]

use std::io::Write as _;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use super::{IO_TIMEOUT, Upstream};
use crate::mcp::framing::read_lsp_message;
use crate::mcp::proxy::Event;
use crate::mcp::test_support::{framed, read_byte_by_byte};

/// A proxy's connection that listens, the spyc's end of it, and what the
/// proxy's loop hears.
fn listening() -> (Upstream, UnixStream, Receiver<Event>) {
    let (ours, spyc) = UnixStream::pair().unwrap();
    let mut up = Upstream::new(ours, IO_TIMEOUT).unwrap();
    let (tx, events) = mpsc::channel();
    up.listen(0, tx);
    (up, spyc, events)
}

/// Once the proxy listens, its reads of the spyc never wait: one made with
/// nothing there fails here, and the spyc would be taken for gone on it.
#[test]
fn the_proxy_waits_for_its_spyc_in_no_read() {
    let (up, mut spyc, events) = listening();
    let mut word = None;
    read_byte_by_byte(&mut spyc, &up.writer, &framed("{}"), || {
        word = word.take().or_else(|| events.try_recv().ok());
        word.is_some()
    });
    let word = word.or_else(|| events.recv().ok());
    assert!(
        matches!(&word, Some(Event::Spyc { msg, .. }) if msg == "{}"),
        "a spyc still there was taken for gone"
    );
}

/// What a spyc said as the proxy bound to it, read ahead of its turn, is the
/// first the loop hears.
#[test]
fn what_was_read_before_the_proxy_listened_is_heard_first() {
    let (ours, mut spyc) = UnixStream::pair().unwrap();
    let mut up = Upstream::new(ours, IO_TIMEOUT).unwrap();
    let three = [framed("1"), framed("2"), framed("3")].concat();
    let (most, last) = three.split_at(three.len() - 1);
    spyc.write_all(most).unwrap();
    let first = up.reader.as_mut().and_then(|r| read_lsp_message(r).ok());
    assert_eq!(first.as_deref(), Some("1"));
    let (tx, events) = mpsc::channel();
    up.listen(0, tx);
    spyc.write_all(last).unwrap();
    for want in ["2", "3"] {
        let word = events.recv().expect("the reader says something");
        assert!(matches!(&word, Event::Spyc { msg, .. } if msg == want));
    }
}

/// The spyc's side ends as the proxy's reader comes to wait for it, at ever
/// other moments: the loop hears of each end, the connection still open there.
#[test]
fn every_end_of_a_spycs_side_is_heard() {
    for round in 0..10_000_u32 {
        let (_up, spyc, events) = listening();
        for _ in 0..round % 500 {
            std::hint::spin_loop();
        }
        spyc.shutdown(Shutdown::Write).unwrap();
        let mut word = None;
        crate::patience::until("word of the end", Duration::from_micros(50), || {
            word = word.take().or_else(|| events.try_recv().ok());
            word.is_some()
        });
        assert!(matches!(word, Some(Event::SpycGone { .. })), "{round}");
    }
}
